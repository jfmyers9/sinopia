//! Liang pattern matching. Only the word overflowing a line needs lookup.
//! Positions in the mask are byte offsets into the unmodified source token.
pub(crate) const WORD: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Language {
    #[default]
    American,
    British,
    French,
    Spanish,
    Other,
}

impl Language {
    pub(crate) fn from_tag(tag: &str) -> Self {
        let mut parts = tag.trim().split(['-', '_']);
        let primary = parts.next().unwrap_or("");
        if primary.eq_ignore_ascii_case("en") {
            if parts.any(|p| p.eq_ignore_ascii_case("gb")) {
                Self::British
            } else {
                Self::American
            }
        } else if primary.eq_ignore_ascii_case("fr") {
            Self::French
        } else if primary.eq_ignore_ascii_case("es") {
            Self::Spanish
        } else {
            Self::Other
        }
    }

    pub(crate) fn breaks(self, token: &str) -> u64 {
        macro_rules! dictionary {
            ($name:literal, $right:literal) => {
                Dictionary {
                    edges: include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".edges")),
                    scores: include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".scores")),
                    right: $right,
                }
            };
        }
        let dict = match self {
            Self::American => dictionary!("en-us", 3),
            Self::British => dictionary!("en-gb", 3),
            Self::French => dictionary!("fr", 2),
            Self::Spanish => dictionary!("es", 2),
            Self::Other => return 0,
        };
        let prefix = &token[..token.ceil_char_boundary(WORD + 1)];
        let token = prefix.split_whitespace().next().unwrap_or("");
        if token.len() > WORD || token.len() < 2 + dict.right {
            return 0;
        }
        let bare = token.trim_start_matches(['“', '‘', '«', '"', '\'', '(', '[']);
        let offset = token.len() - bare.len();
        let word = bare.trim_end_matches([
            '.', ',', ':', ';', '!', '?', '”', '’', '»', '"', '\'', ')', ']',
        ]);
        let mut lower = [0u8; WORD + 2];
        lower[0] = b'.';
        // Do not guess at identifiers, abbreviations, combining sequences,
        // or words containing a publisher-supplied soft hyphen.
        let mut count = 0;
        for (at, original) in word.char_indices() {
            let ch = if at == 0 {
                original.to_lowercase().next().unwrap()
            } else {
                original
            };
            if !(ch.is_ascii_lowercase()
                || (self == Self::French && "àâçèéêîïôûœùüëÿäö".contains(ch))
                || (self == Self::Spanish && "áéíñóúü".contains(ch)))
                || ch.len_utf8() != original.len_utf8()
            {
                return 0;
            }
            ch.encode_utf8(&mut lower[1 + at..]);
            count += 1;
        }
        if count < 2 + dict.right {
            return 0;
        }
        lower[word.len() + 1] = b'.';
        let mut weights = [0u8; WORD + 3];
        dict.score(&lower[..word.len() + 2], &mut weights);
        let mut mask = 0;
        for (at, _) in word.char_indices().skip(2).take(count - 1 - dict.right) {
            if weights[1 + at] % 2 == 1 {
                mask |= 1 << (offset + at);
            }
        }
        mask
    }
}

struct Dictionary {
    edges: &'static [u8],
    scores: &'static [u8],
    right: usize,
}

impl Dictionary {
    fn score(&self, word: &[u8], weights: &mut [u8]) {
        let (edges, _) = self.edges.as_chunks::<5>();
        for start in 0..word.len() {
            let mut node = 0usize;
            for &ch in &word[start..] {
                let len = usize::from(edges[node][0]);
                let children = &edges[node + 1..][..len];
                let Ok(i) = children.binary_search_by_key(&ch, |edge| edge[0]) else {
                    break;
                };
                let [_, a, b, c, d] = children[i];
                let scores = &self.scores[usize::from(u16::from_le_bytes([c, d]))..];
                for (dst, &weight) in weights[start..]
                    .iter_mut()
                    .zip(&scores[1..][..usize::from(scores[0])])
                {
                    *dst = (*dst).max(weight);
                }
                node = usize::from(u16::from_le_bytes([a, b]));
                if node == 0 {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[test]
    fn matching_respects_language_minima_exceptions_and_source_bytes() {
        for (tag, expected) in [
            ("en-US", "hy-phen-ation"),
            ("EN-gb", "hy-phen-a-tion"),
            ("en-GB", "uni-ver-sity"),
            ("en", "project"),
            ("en-US", "“Au-to-matic,”"),
            ("es-MX", "te-lé-fono"),
            ("fr-CA", "élec-tri-ci-té"),
            ("de", "automatic"),
            ("fr", "e\u{301}lectricite"),
            ("en", "auto\u{ad}matic"),
            ("en", "https://example.org"),
        ] {
            let input = expected.replace('-', "");
            let points = Language::from_tag(tag).breaks(&input);
            let mut actual = String::new();
            for (i, ch) in input.char_indices() {
                if points & (1 << i) != 0 {
                    actual.push('-');
                }
                actual.push(ch);
            }
            assert_eq!(actual, expected, "{tag}");
        }
        let long = "automatic".repeat(1000);
        assert_eq!(Language::American.breaks(&long), 0);
    }
}
