mod support;

use geogenius::trigram::{similarity, trigrams};
use proptest::prelude::*;
use support::golden;

#[test]
fn golden_trigram_cases() {
    let cases: Vec<serde_json::Value> = golden::load("trigram.json");
    for case in cases {
        let id = case["id"].as_str().unwrap();
        if let Some(text) = case.get("text").and_then(|v| v.as_str()) {
            let got = trigrams(text);
            let expected: std::collections::BTreeSet<String> = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            assert_eq!(got, expected, "{id}");
            continue;
        }
        let got = similarity(case["a"].as_str().unwrap(), case["b"].as_str().unwrap());
        let expected = case["expected"].as_f64().unwrap();
        assert!((got - expected).abs() <= 1e-6, "{id}: {got} vs {expected}");
    }
}

#[test]
fn word_two_words_is_four_elevenths() {
    assert!((similarity("word", "two words") - 4.0 / 11.0).abs() < 1e-12);
}

#[test]
fn cat_trigrams_match_the_manual() {
    let got = trigrams("cat");
    let expected: std::collections::BTreeSet<String> = ["  c", " ca", "cat", "at "]
        .into_iter()
        .map(str::to_string)
        .collect();
    assert_eq!(got, expected);
}

#[test]
fn similarity_is_symmetric_and_bounded() {
    let mut runner = proptest::test_runner::TestRunner::default();
    runner
        .run(
            &("[a-zA-Z0-9 .'-]{0,24}", "[a-zA-Z0-9 .'-]{0,24}"),
            |(a, b)| {
                let ab = similarity(&a, &b);
                let ba = similarity(&b, &a);
                prop_assert!((ab - ba).abs() < 1e-12);
                prop_assert!((0.0..=1.0).contains(&ab));
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn non_alphanumerics_split_words() {
    assert_eq!(similarity("St. Louis", "st louis"), 1.0);
}

#[test]
fn accented_letters_are_letters() {
    let grams = trigrams("Cañon City");
    assert!(grams.contains("cañ"), "{grams:?}");
}
