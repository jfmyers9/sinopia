//! Portable catalog policy. Hosts supply HTTP, storage and URL resolution.
//!
//! Hosts bound the raw input and URL before calling these routines. Query
//! expansion uses a caller buffer. Transfers retain no URLs or credentials.

pub mod browse;
pub mod catalog;
pub mod response;
pub mod transfer;

/// OPDS Basic credentials only. Hosts handle anonymous feeds separately
/// and may impose stricter keyboard, protocol and byte limits.
pub fn valid_basic_credentials(user: &str, password: &str) -> bool {
    !user.is_empty()
        && !password.is_empty()
        && user.len().saturating_add(password.len()) <= 2048
        && !user.contains(':')
        && !user.chars().chain(password.chars()).any(char::is_control)
}

const PLACEHOLDER: &str = "{searchTerms}";
pub const MAX_QUERY_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub enum QueryError {
    TooLong,
    Invalid,
}

/// Validated before the host requests an OpenSearch description.
pub struct SearchTerms<'a>(&'a str);

impl<'a> SearchTerms<'a> {
    pub fn new(input: &'a str) -> Result<Self, QueryError> {
        let terms = input.trim();
        if terms.len() > MAX_QUERY_BYTES {
            return Err(QueryError::TooLong);
        }
        if terms.is_empty() || terms.chars().any(char::is_control) {
            return Err(QueryError::Invalid);
        }
        Ok(Self(terms))
    }
}

/// The fixed parts of the serialized query around one search value.
pub struct QueryTemplate<'a> {
    before: &'a str,
    after: &'a str,
}

impl<'a> QueryTemplate<'a> {
    /// Check the raw advertisement too, since URL resolution can remove
    /// path segments or escape unsupported placeholders. `query` must come
    /// from the host URL parser, excluding the leading question mark.
    pub fn parse(advertised: &str, query: &'a str) -> Option<Self> {
        split_placeholder(advertised)?;
        let (before, after) = split_placeholder(query)?;
        let parameter = before.rsplit('&').next()?;
        parameter.contains('=').then_some(Self { before, after })
    }

    /// Expand into a serialized query, preserving the surrounding bytes.
    /// Insufficient space leaves the buffer untouched. Each input byte
    /// requires at most three bytes of form-encoded output.
    pub fn expand<'out>(
        &self,
        terms: &SearchTerms<'_>,
        output: &'out mut [u8],
    ) -> Option<&'out str> {
        let mut length = self.before.len().checked_add(self.after.len())?;
        for byte in terms.0.bytes() {
            length = length.checked_add(if escaped(byte) { 3 } else { 1 })?;
        }
        let output = output.get_mut(..length)?;
        let mut cursor = self.before.len();
        output[..cursor].copy_from_slice(self.before.as_bytes());
        for byte in terms.0.bytes() {
            if escaped(byte) {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                output[cursor] = b'%';
                output[cursor + 1] = HEX[(byte >> 4) as usize];
                output[cursor + 2] = HEX[(byte & 15) as usize];
                cursor += 3;
            } else {
                output[cursor] = if byte == b' ' { b'+' } else { byte };
                cursor += 1;
            }
        }
        output[cursor..].copy_from_slice(self.after.as_bytes());
        core::str::from_utf8(output).ok()
    }
}

fn escaped(byte: u8) -> bool {
    !matches!(byte, b' ' | b'*' | b'-' | b'.' | b'_') && !byte.is_ascii_alphanumeric()
}

fn split_placeholder(input: &str) -> Option<(&str, &str)> {
    let (before, after) = input.split_once(PLACEHOLDER)?;
    if before.contains(['{', '}']) || after.contains(['{', '}']) {
        return None;
    }
    Some((before, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMS: &str = "q={searchTerms}";

    #[test]
    fn trims_unicode_and_rejects_blank_or_embedded_controls() {
        for input in ["", " \t\u{3000}", "a\0b", "a\nb", "a\u{80}b"] {
            assert!(matches!(SearchTerms::new(input), Err(QueryError::Invalid)));
        }
        let terms = SearchTerms::new("\u{3000}clock\r\n").unwrap();
        let template = QueryTemplate::parse("/books?q={searchTerms}", PARAMS).unwrap();
        assert_eq!(template.expand(&terms, &mut [0; 7]), Some("q=clock"));
    }

    #[test]
    fn one_literal_placeholder_must_be_in_a_query_value() {
        for query in [
            "",
            "q=%7BsearchTerms%7D",
            "q={searchTerms?}",
            "{searchTerms}=v",
            "a=1&{searchTerms}",
            "q={searchTerms}&n={count}",
            "q={{searchTerms}}",
            "q={searchTerms}&q={searchTerms}",
        ] {
            assert!(QueryTemplate::parse(query, query).is_none(), "{query}");
        }
        assert!(QueryTemplate::parse("/{count}/../?q={searchTerms}", PARAMS).is_none());
        assert!(QueryTemplate::parse("/{searchTerms}?q=fixed", "q=fixed").is_none());
        assert!(QueryTemplate::parse("?q={searchTerms}", "scope=all&{searchTerms}=x").is_none());
    }

    #[test]
    fn form_encoding_preserves_fixed_parameters_and_encodes_utf8_bytes() {
        let query = "scope=a%2Fb&q=pre-{searchTerms}-post&page=1";
        let template = QueryTemplate::parse(query, query).unwrap();
        let terms = SearchTerms::new("A9*.-_ ~+&=%#/?時計🌊").unwrap();
        let expected = "scope=a%2Fb&q=pre-A9*.-_+%7E%2B%26%3D%25%23%2F%3F%E6%99%82%E8%A8%88%F0%9F%8C%8A-post&page=1";
        let mut buffer = [0; 128];
        assert_eq!(
            template.expand(&terms, &mut buffer[..expected.len()]),
            Some(expected)
        );
    }

    #[test]
    fn byte_limit_and_worst_case_output_are_inclusive() {
        let input = "é".repeat(MAX_QUERY_BYTES / 2);
        let terms = SearchTerms::new(&input).unwrap();
        let template = QueryTemplate::parse(PARAMS, PARAMS).unwrap();
        const REQUIRED: usize = 2 + 3 * MAX_QUERY_BYTES;
        let mut buffer = [b'!'; REQUIRED];
        assert_eq!(template.expand(&terms, &mut buffer[..REQUIRED - 1]), None);
        assert_eq!(buffer, [b'!'; REQUIRED]);
        let encoded = template.expand(&terms, &mut buffer).unwrap();
        assert_eq!(encoded.len(), REQUIRED);
        assert!(encoded.starts_with("q=%C3%A9") && encoded.ends_with("%C3%A9"));
        assert!(matches!(
            SearchTerms::new(&(input + "x")),
            Err(QueryError::TooLong)
        ));
    }
}
