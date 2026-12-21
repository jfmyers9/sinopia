//! Allocation-free substring search for library rows and catalog entries.

/// Every Unicode whitespace-separated term must occur within one field.
/// Terms can match different fields, in any order, and can share a match.
/// Empty and whitespace-only queries match every row.
///
/// Both sides use the scalar stream produced by `char::to_lowercase`, including
/// multi-scalar expansions. Matching is literal after lowercasing, without
/// normalization, accent removal, locale rules or full Unicode case folding.
///
/// Uses constant auxiliary space. Work per row is linear in query length
/// plus the combined field lengths times the number of terms. Callers
/// control query and metadata lengths. Nothing is truncated.
pub fn matches(query: &str, title: &str, author: &str, filename: &str) -> bool {
    fn lower(text: &str) -> impl Iterator<Item = char> + Clone + '_ {
        text.chars().flat_map(char::to_lowercase)
    }
    let fields = [title, author, filename];
    query
        .split_whitespace()
        .all(|term| has_term(lower(term), fields.into_iter().map(lower)))
}

// Two-Way substring search. Cloned cursors replace random access into a
// lowercase string. Factor the term once and reuse the split for all fields.
fn has_term<I: Iterator<Item = char> + Clone>(
    term: I,
    mut fields: impl Iterator<Item = I>,
) -> bool {
    let (split, period) =
        maximal_suffix(term.clone(), false).max(maximal_suffix(term.clone(), true));
    let mut suffix = term.clone();
    if split > 0 {
        suffix.nth(split - 1);
    }
    let suffix_len = suffix.clone().count();
    let prefix = term.clone().take(split);
    let periodic = prefix.clone().eq(term.clone().skip(period).take(split));

    fields.any(|mut start| {
        let mut right = start.clone();
        if split > 0 && right.nth(split - 1).is_none() {
            return false;
        }
        'search: loop {
            // Compare the right half first. A mismatch after k matching
            // scalars lets us move both cursors forward by k + 1.
            let mut end = right.clone();
            for (k, c) in suffix.clone().enumerate() {
                let Some(next) = end.next() else { return false };
                if next != c {
                    start.nth(k);
                    right = end;
                    continue 'search;
                }
            }
            if prefix.clone().eq(start.clone().take(split)) {
                return true;
            }
            let shift = if periodic {
                // A shift by one period leaves an already matching prefix
                // of length term_len - period. Check only the new tail now.
                // If that fails, at least suffix_len - period scalars
                // of the right half matched, so we can skip those too.
                debug_assert!(period >= split && period <= suffix_len);
                let overlap = split + suffix_len - period;
                if term.clone().skip(overlap).all(|c| end.next() == Some(c)) {
                    return true;
                }
                suffix_len + 1
            } else {
                // A nonperiodic term cannot overlap by more than its
                // shorter half after the whole right half matched.
                split.max(suffix_len)
            };
            if right.nth(shift - 1).is_none() {
                return false;
            }
            start.nth(shift - 1);
        }
    })
}

// Maximal suffix and its period under either alphabet order. Compare the
// current best suffix with each challenger for at most one known period.
fn maximal_suffix(
    mut candidate: impl Iterator<Item = char> + Clone,
    reverse: bool,
) -> (usize, usize) {
    let mut best = candidate.clone();
    let (mut left, mut right, mut period) = (0, 1, 1);
    candidate.next();
    let mut a = best.clone();
    let mut b = candidate.clone();
    let mut compared = 0;
    while let (Some(x), Some(y)) = (a.next(), b.next()) {
        compared += 1;
        if x == y {
            if compared < period {
                continue;
            }
            right += period;
            candidate = b;
        } else if (x < y) != reverse {
            left = right;
            best = candidate.clone();
            right += 1;
            candidate.next();
            period = 1;
        } else {
            right += compared;
            candidate = b;
            period = right - left;
        }
        a = best.clone();
        b = candidate.clone();
        compared = 0;
    }
    (left, period)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, string::String};
    use core::cell::Cell;

    #[test]
    fn whitespace_terms_can_overlap_and_span_different_fields_in_any_order() {
        let row = |query| matches(query, "A Sea of Stars", "Ursula Le Guin", "first-copy.EPUB");
        assert!(matches("", "", "", ""));
        assert!(matches(" \t\n\u{2003}\u{a0}\u{3000}", "", "", ""));
        assert!(!matches("x", "", "", ""));
        assert!(row("  .epub\tGuIN\nSEA\u{a0}urs\u{3000}stAR  "));
        assert!(row("star stars STAR"));
        assert!(row("T-CO"));
        assert!(!row("sea guin copy absent"));
        assert!(!row("sea*"));
        assert!(!matches("seastar", "sea", "star", ""));
        assert!(!matches("s.tar", "", "s.", "tar"));
    }

    #[test]
    fn scalar_lowercase_handles_expansions_on_either_side() {
        assert!(matches("кни γη 東京", "КНИГА", "ΓΗ", "東京.epub"));
        assert!(matches("𐐨", "𐐀", "", ""));
        assert!(matches("İST", "", "xi\u{307}stanbul", ""));
        assert!(matches("i\u{307}s", "İSTANBUL", "", ""));
        assert!(matches("\u{307}S", "", "", "İstanbul"));
        assert!(matches("i", "İ", "", ""));
        assert!(!matches("is", "İstanbul", "", ""));
        assert!(!matches("İ", "i", "", ""));
        assert!(!matches("café", "cafe\u{301}", "", ""));
        assert!(!matches("strasse", "Straße", "", ""));
    }

    #[test]
    fn overlapping_and_periodic_candidates_agree_with_materialized_lowercase() {
        assert!(matches("ababab", "xbababab", "", ""));
        assert!(matches("ababab", "xbababcbababab", "", ""));
        assert!(!matches("ababab", "xbababcb", "", ""));

        // Enumerate short UTF-8 strings so shifts encounter every alignment,
        // including matches that start or end inside an expansion.
        fn sample(mut n: usize) -> String {
            let mut s = String::new();
            while n != 0 {
                n -= 1;
                s.push(['i', 'İ', '\u{307}'][n % 3]);
                n /= 3;
            }
            s
        }
        let lower = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<String>();
        for i in 1..=120 {
            let term = sample(i);
            let expected = lower(&term);
            for j in 0..=363 {
                let field = sample(j);
                assert_eq!(
                    matches(&term, &field, "", ""),
                    lower(&field).contains(&expected),
                    "{term:?} in {field:?}"
                );
            }
        }
    }

    #[test]
    fn long_terms_are_never_truncated_or_limited_to_the_first_fields() {
        let prefix = "É".repeat(16_384);
        let term = format!("{prefix}İ");
        let filename = format!("{}i\u{307}.epub", "é".repeat(32_768));
        assert!(matches(&term, "", "", &filename));
        assert!(!matches(&term, &prefix, &prefix, &prefix));
        assert!(!matches(
            &format!("{}missing", "é ".repeat(1024)),
            "É",
            "",
            ""
        ));
    }

    #[test]
    fn repeated_near_matches_take_linear_work() {
        fn counted<'a>(
            s: &'a str,
            visits: &'a Cell<usize>,
        ) -> impl Iterator<Item = char> + Clone + 'a {
            s.chars().inspect(move |_| visits.set(visits.get() + 1))
        }
        let field = "a".repeat(32_768);
        let run = "a".repeat(4096);
        for term in [format!("{run}b"), format!("b{run}"), format!("{run}b{run}")] {
            // Count cursor advances, including cloned iterators. Input
            // construction and test instrumentation are outside the matcher.
            let visits = Cell::new(0);
            assert!(!has_term(
                counted(&term, &visits),
                core::iter::once(counted(&field, &visits))
            ));
            assert!(visits.get() <= 16 * (term.len() + field.len()));
        }
    }
}
