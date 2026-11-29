use citeproc_io::SmartString;
use csl::PageRangeFormat;

fn to_parse_format(prf: PageRangeFormat) -> citeproc_parse::PageRangeFormat {
    match prf {
        PageRangeFormat::Expanded => citeproc_parse::PageRangeFormat::Expanded,
        PageRangeFormat::Minimal => citeproc_parse::PageRangeFormat::Minimal,
        PageRangeFormat::MinimalTwo => citeproc_parse::PageRangeFormat::MinimalTwo,
        PageRangeFormat::Chicago => citeproc_parse::PageRangeFormat::Chicago,
        PageRangeFormat::Chicago15 => citeproc_parse::PageRangeFormat::Chicago15,
        PageRangeFormat::Chicago16 => citeproc_parse::PageRangeFormat::Chicago16,
    }
}

/// Formats an entire page range string using `citeproc_parse::page::format_page_range`.
pub fn format_page_range(
    input: &str,
    prf: Option<PageRangeFormat>,
    range_delimiter: &str,
) -> String {
    citeproc_parse::page::format_page_range(input, prf.map(to_parse_format), range_delimiter)
}

/// Returns the formatted second endpoint of a numeric page range (preserving leading zeros
/// such as `"08"` in `minimal-two`).
pub fn format_range_second(prf: PageRangeFormat, first: u32, second: u32) -> SmartString {
    const DELIM: &str = "\u{2013}";
    let raw = format!("{}-{}", first, second);
    let formatted = format_page_range(&raw, Some(prf), DELIM);
    if let Some((_, rhs)) = formatted.split_once(DELIM) {
        SmartString::from(rhs)
    } else {
        SmartString::from(second.to_string())
    }
}

/// Returns the second number with the page range format applied.
#[allow(dead_code)]
pub fn truncate_prf(prf: PageRangeFormat, first: u32, second: u32) -> u32 {
    format_range_second(prf, first, second)
        .parse::<u32>()
        .unwrap_or(second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_range_chicago() {
        fn go(a: u32, b: u32) -> u32 {
            truncate_prf(PageRangeFormat::Chicago, a, b)
        }
        // https://docs.citationstyles.org/en/stable/specification.html#appendix-v-page-range-formats
        // 1
        assert_eq!(go(3, 10), 10);
        assert_eq!(go(71, 72), 72);
        // 2
        assert_eq!(go(100, 104), 104);
        assert_eq!(go(600, 613), 613);
        assert_eq!(go(1100, 1123), 1123);
        // 3
        assert_eq!(go(101, 108), 8);
        assert_eq!(go(107, 108), 8);
        assert_eq!(go(505, 517), 17);
        assert_eq!(go(1002, 1006), 6);
        // 4
        assert_eq!(go(321, 325), 25);
        assert_eq!(go(415, 532), 532);
        assert_eq!(go(11564, 11568), 68);
        assert_eq!(go(13792, 13803), 803);
        // 5 (force 4 digits where 3 are different in Chicago 15)
        assert_eq!(go(1496, 1504), 1504);
        assert_eq!(go(2787, 2816), 2816);
        // but if only two digits different, don't
        assert_eq!(go(1486, 1496), 96);
    }

    #[test]
    fn page_range_chicago_15_and_16() {
        assert_eq!(format_range_second(PageRangeFormat::Chicago15, 1496, 1504), "1504");
        assert_eq!(format_range_second(PageRangeFormat::Chicago16, 1496, 1504), "504");
        assert_eq!(format_range_second(PageRangeFormat::Chicago16, 2787, 2816), "816");
        assert_eq!(format_range_second(PageRangeFormat::Chicago16, 101, 108), "8");
        assert_eq!(format_range_second(PageRangeFormat::Chicago16, 100, 104), "104");
    }

    #[test]
    fn page_range_minimal_and_expanded() {
        assert_eq!(format_range_second(PageRangeFormat::Minimal, 101, 108), "8");
        assert_eq!(format_range_second(PageRangeFormat::MinimalTwo, 101, 108), "08");
        assert_eq!(format_range_second(PageRangeFormat::Expanded, 103, 4), "104");
        assert_eq!(format_range_second(PageRangeFormat::Expanded, 133, 54), "154");
    }
}
