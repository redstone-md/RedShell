//! A small subsequence fuzzy matcher (fzf-ish scoring, no allocations).

/// Returns a score (higher is better) when every char of `needle` appears in
/// order in `haystack`, case-insensitively. Rewards consecutive runs and
/// matches at word starts.
pub fn score(needle: &str, haystack: &str) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut needle_chars = needle.chars().flat_map(char::to_lowercase).peekable();
    let mut score = 0i64;
    let mut prev_matched = false;
    let mut prev_char: Option<char> = None;
    for (idx, ch) in haystack.chars().enumerate() {
        let Some(&want) = needle_chars.peek() else { break };
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        if lower == want {
            needle_chars.next();
            score += 10;
            if prev_matched {
                score += 15;
            }
            let word_start =
                prev_char.is_none_or(|p| !p.is_alphanumeric()) || (p_is_lower(prev_char) && ch.is_uppercase());
            if word_start {
                score += 20;
            }
            if idx == 0 {
                score += 10;
            }
            prev_matched = true;
        } else {
            prev_matched = false;
            score -= 1;
        }
        prev_char = Some(ch);
    }
    needle_chars.peek().is_none().then_some(score)
}

fn p_is_lower(c: Option<char>) -> bool {
    c.is_some_and(char::is_lowercase)
}

/// Filters and sorts `items` by fuzzy score against `query`.
pub fn filter<'a, T>(query: &str, items: impl IntoIterator<Item = &'a T>, key: impl Fn(&T) -> String) -> Vec<&'a T>
where
    T: 'a,
{
    let mut scored: Vec<(i64, usize, &T)> =
        items.into_iter().enumerate().filter_map(|(i, item)| score(query, &key(item)).map(|s| (s, i, item))).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_subsequence() {
        assert!(score("nt", "New Tab").is_some());
        assert!(score("xyz", "New Tab").is_none());
    }

    #[test]
    fn prefers_word_starts() {
        let a = score("nt", "New Tab").unwrap();
        let b = score("nt", "pointer").unwrap();
        assert!(a > b);
    }

    #[test]
    fn filter_orders() {
        let items = vec!["Close Tab".to_string(), "New Tab".to_string(), "Settings".to_string()];
        let out = filter("nt", &items, |s| s.clone());
        assert_eq!(out[0], "New Tab");
    }
}
