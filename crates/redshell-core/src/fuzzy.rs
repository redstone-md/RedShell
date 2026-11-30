//! A small fuzzy matcher for pickers.
//!
//! Every needle character (whitespace ignored) must appear in order in the
//! haystack, case-insensitively. The best alignment is found with a dynamic
//! program that rewards consecutive runs and word starts. A character that
//! is neither consecutive to the previous match nor at a word start is
//! "scattered", as is a first character in the middle of a word unless the
//! whole match is one run. Scattered characters are penalised and at most
//! one in six is allowed, so `split` finds "Split Right" but not
//! "Plugins: Show Loaded Plugins (plugins.list)".

use std::ops::Range;

const BASE: i64 = 16;
const CONSECUTIVE: i64 = 24;
const WORD_START: i64 = 20;
const HAY_START: i64 = 12;
const SCATTERED: i64 = -30;
const NONE: i64 = i64::MIN / 4;

/// Returns a score (higher is better) when `needle` matches `haystack`.
pub fn score(needle: &str, haystack: &str) -> Option<i64> {
    best_match(needle, haystack).map(|(s, _)| s)
}

/// Like [`score`], plus the byte ranges of `haystack` that matched (merged
/// into runs), for highlighting.
pub fn match_ranges(needle: &str, haystack: &str) -> Option<(i64, Vec<Range<usize>>)> {
    let (score, positions) = best_match(needle, haystack)?;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (start, len) in positions {
        match ranges.last_mut() {
            Some(last) if last.end == start => last.end = start + len,
            _ => ranges.push(start..start + len),
        }
    }
    Some((score, ranges))
}

/// Best alignment: score and the (byte offset, byte length) of each matched char.
fn best_match(needle: &str, haystack: &str) -> Option<(i64, Vec<(usize, usize)>)> {
    let needle: Vec<char> = needle.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Some((0, Vec::new()));
    }
    let hay: Vec<(usize, char)> = haystack.char_indices().collect();
    let (n, m) = (needle.len(), hay.len());
    if n > m {
        return None;
    }
    let lower: Vec<char> = hay.iter().map(|&(_, c)| c.to_lowercase().next().unwrap_or(c)).collect();
    let word_start: Vec<bool> = (0..m)
        .map(|k| {
            let c = hay[k].1;
            k == 0 || {
                let p = hay[k - 1].1;
                !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase())
            }
        })
        .collect();

    // dp[i][k]: best score with needle[i] matched at hay[k]; parent[i][k]: where needle[i-1] was.
    let mut dp = vec![vec![NONE; m]; n];
    let mut parent = vec![vec![usize::MAX; m]; n];
    for k in 0..m {
        if lower[k] == needle[0] {
            let mut s = BASE + if word_start[k] { WORD_START } else { 0 };
            if k == 0 {
                s += HAY_START;
            }
            dp[0][k] = s - k.min(20) as i64 / 4;
        }
    }
    for i in 1..n {
        // Best (score, index) of the previous row strictly before k - 1.
        let mut best_before: (i64, usize) = (NONE, usize::MAX);
        for k in 1..m {
            if k >= 2 && dp[i - 1][k - 2] > best_before.0 {
                best_before = (dp[i - 1][k - 2], k - 2);
            }
            if lower[k] != needle[i] {
                continue;
            }
            let consecutive = dp[i - 1][k - 1];
            let (jump, from) = best_before;
            let jump = if jump == NONE {
                NONE
            } else {
                let gap = (k - from - 1).min(16) as i64;
                jump - gap + if word_start[k] { WORD_START } else { SCATTERED }
            };
            let consecutive = if consecutive == NONE { NONE } else { consecutive + CONSECUTIVE };
            let (s, p) = if consecutive >= jump { (consecutive, k - 1) } else { (jump, from) };
            if s != NONE {
                dp[i][k] = s + BASE;
                parent[i][k] = p;
            }
        }
    }

    let (end, &best) = dp[n - 1].iter().enumerate().max_by_key(|&(k, s)| (*s, std::cmp::Reverse(k)))?;
    if best == NONE {
        return None;
    }
    let mut positions = vec![0usize; n];
    let mut k = end;
    for i in (0..n).rev() {
        positions[i] = k;
        k = parent[i][k];
    }
    let mut scattered = positions.windows(2).filter(|w| w[1] != w[0] + 1 && !word_start[w[1]]).count();
    // Starting mid-word is fine for a contiguous substring ("plug" in
    // "unplugged"), but not as the first of several fragments.
    let contiguous = positions.windows(2).all(|w| w[1] == w[0] + 1);
    if !word_start[positions[0]] && !contiguous {
        scattered += 1;
    }
    if scattered > n / 6 {
        return None;
    }
    Some((best, positions.into_iter().map(|k| (hay[k].0, hay[k].1.len_utf8())).collect()))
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
        assert!(score("", "anything").is_some());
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

    #[test]
    fn rejects_scattered_matches() {
        assert!(score("split", "Pane: Split Right pane.split_right").is_some());
        assert!(score("split", "Pane: Split Down pane.split_down").is_some());
        assert!(score("split", "Plugins: Show Loaded Plugins  plugins.list").is_none());
        assert!(score("tab", "Settings: Edit config.toml").is_none());
    }

    #[test]
    fn matches_word_prefixes_and_phrases() {
        assert!(score("sr", "Split Right").is_some());
        assert!(score("attach tmux natively", "Multiplexer: Attach tmux Session Natively…").is_some());
        assert!(score("reload config", "Settings: Reload Configuration").is_some());
        assert!(score("plug", "unplugged").is_some());
        // Longer queries tolerate a stray character.
        assert!(score("thme", "Theme").is_none());
        assert!(score("restrt session", "Terminal: Restart Session").is_some());
    }

    #[test]
    fn contiguous_beats_word_prefixes() {
        let contiguous = score("split", "Pane: Split Right").unwrap();
        let prefixes = score("split", "Session Plus Lite").unwrap_or(i64::MIN);
        assert!(contiguous > prefixes);
    }

    #[test]
    fn ranges_cover_matched_characters() {
        assert_eq!(match_ranges("nt", "New Tab").unwrap().1, vec![0..1, 4..5]);
        assert_eq!(match_ranges("split", "Pane: Split Right").unwrap().1, vec![6..11]);
        assert_eq!(match_ranges("ö", "Föö").unwrap().1, vec![1..3]);
    }
}
