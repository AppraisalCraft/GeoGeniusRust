//! pg_trgm-compatible name similarity.

use std::collections::BTreeSet;

/// Minimum similarity for a name-search match.
pub const SIMILARITY_THRESHOLD: f64 = 0.3;

/// Lowercase a name for trigram extraction.
pub fn normalize(s: &str) -> String {
    s.to_lowercase()
}

/// Distinct padded trigrams of every word.
pub fn trigrams(s: &str) -> BTreeSet<String> {
    let normalized = normalize(s);
    let mut grams = BTreeSet::new();
    let mut word = String::new();
    for ch in normalized.chars() {
        if ch.is_alphanumeric() {
            word.push(ch);
        } else if !word.is_empty() {
            add_word(&word, &mut grams);
            word.clear();
        }
    }
    if !word.is_empty() {
        add_word(&word, &mut grams);
    }
    grams
}

/// Shared distinct trigrams over total distinct trigrams.
pub fn similarity(a: &str, b: &str) -> f64 {
    let left = trigrams(a);
    let right = trigrams(b);
    if left.is_empty() && right.is_empty() {
        return 0.0;
    }
    let shared = left.intersection(&right).count();
    let total = left.union(&right).count();
    if total == 0 {
        0.0
    } else {
        shared as f64 / total as f64
    }
}

fn add_word(word: &str, grams: &mut BTreeSet<String>) {
    let padded: Vec<char> = format!("  {word} ").chars().collect();
    if padded.len() < 3 {
        return;
    }
    for window in padded.windows(3) {
        grams.insert(window.iter().collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cat_unit_trigrams() {
        let got = trigrams("cat");
        let expected: BTreeSet<String> = ["  c", " ca", "cat", "at "]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn threshold_is_three_tenths() {
        assert_eq!(SIMILARITY_THRESHOLD, 0.3);
    }
}
