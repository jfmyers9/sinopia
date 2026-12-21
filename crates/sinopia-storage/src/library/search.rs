//! Every whitespace-separated query term may match any field.
pub fn matches(query: &str, title: &str, author: &str, filename: &str) -> bool {
    query.split_whitespace().all(|term| {
        [title, author, filename].iter().any(|s| {
            s.char_indices().any(|(i, _)| {
                let mut field = s[i..].chars().flat_map(char::to_lowercase);
                term.chars()
                    .flat_map(char::to_lowercase)
                    .all(|c| field.next() == Some(c))
            })
        })
    })
}
