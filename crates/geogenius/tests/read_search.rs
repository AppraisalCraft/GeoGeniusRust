mod support;

use geogenius::Error;
use geogenius::catalog::Catalog;
use geogenius::read::{Filter, Limit, MatchMethod, Snapshot};
use geogenius::trigram::{SIMILARITY_THRESHOLD, similarity};
use geogenius::writer::NameKind;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRunner};
use std::collections::BTreeMap;
use support::fixture::{Spec, catalog, complete, keys, serving};

/// Point areas with these official names, coded 00, 01 and so on.
fn named(names: &[&str]) -> Spec {
    let mut spec = Spec::empty();
    for (i, name) in names.iter().enumerate() {
        spec.area("zip", &format!("{i:02}"), name).centroid = Some((1.0, 1.0));
    }
    spec
}

fn search(snapshot: &Snapshot, query: &str) -> String {
    let rows = snapshot
        .search_areas(query, Limit::Default, &Filter::default())
        .unwrap();
    keys(&rows).join(" ")
}

fn open(spec: &Spec) -> (tempfile::TempDir, Catalog, Snapshot) {
    let (dir, catalog) = serving(spec);
    let snapshot = catalog.snapshot().unwrap();
    (dir, catalog, snapshot)
}

#[test]
fn similar_name_matches_with_its_score() {
    let (_dir, _catalog, snapshot) = open(&named(&["Springfield", "Portland"]));
    let rows = snapshot
        .search_areas("Springfeild", Limit::Default, &Filter::default())
        .unwrap();
    assert_eq!(keys(&rows), ["zip:00"]);
    assert_eq!(rows[0].match_method, MatchMethod::Name);
    let expected = similarity("Springfield", "Springfeild");
    assert!((rows[0].score.unwrap() - expected).abs() < 1e-12);
}

#[test]
fn prefix_matches_below_the_threshold_in_any_case() {
    let name = "Harris County and Its Many Unincorporated Places";
    assert!(similarity(name, "har") < SIMILARITY_THRESHOLD);
    let (_dir, _catalog, snapshot) = open(&named(&[name, "Shahar"]));
    for query in ["har", "HAR", "hArRiS c"] {
        let rows = snapshot
            .search_areas(query, Limit::Default, &Filter::default())
            .unwrap();
        assert_eq!(keys(&rows)[0], "zip:00", "{query}");
        assert_eq!(rows[0].score, Some(similarity(name, query)));
    }
}

#[test]
fn percent_and_underscore_are_literal() {
    let (_dir, _catalog, snapshot) = open(&named(&[
        "1000 Oaks Boulevard Community",
        "100% Pure",
        "axb",
        "a_b",
    ]));
    assert!(!search(&snapshot, "100%").contains("zip:00"));
    assert!(search(&snapshot, "100%").contains("zip:01"));
    assert_eq!(search(&snapshot, "a_b"), "zip:03");
    assert_eq!(search(&snapshot, "%"), "");
}

#[test]
fn best_name_per_area_wins_ties_by_name() {
    let mut spec = named(&["Saint Paul", "Alpha Bravo"]);
    spec.name("zip", "00", "St Paul", NameKind::Alias);
    // Same trigrams as the official name, so the same score, and later in order.
    spec.name("zip", "01", "Bravo Alpha", NameKind::Alias);
    spec.area("zip", "02", "Alpha-Bravo").centroid = Some((1.0, 1.0));
    let (_dir, _catalog, snapshot) = open(&spec);
    let rows = snapshot
        .search_areas("st paul", Limit::Default, &Filter::default())
        .unwrap();
    assert_eq!((rows.len(), rows[0].score), (1, Some(1.0)));
    // The row carries the official name whichever name matched.
    assert_eq!(rows[0].name.as_deref(), Some("Saint Paul"));
    // "Alpha Bravo" < "Alpha-Bravo" < "Bravo Alpha".
    assert_eq!(search(&snapshot, "bravo alpha"), "zip:01 zip:02");
}

#[test]
fn order_is_score_then_matched_name_then_area_key() {
    let (_dir, _catalog, snapshot) = open(&named(&[
        "Lake City",
        "Lake Cove",
        "Lake City",
        "City Lake",
        "Lake",
    ]));
    assert_eq!(
        search(&snapshot, "Lake City"),
        "zip:03 zip:00 zip:02 zip:04 zip:01"
    );
}

/// Names that match "Probeton" about equally well.
fn probes(area_type: &str, prefix: &str, count: usize) -> Spec {
    let mut spec = Spec::empty();
    for i in 0..count {
        let code = format!("{prefix}{i:02}");
        spec.area(area_type, &code, &format!("Probeton {i:02}"))
            .centroid = Some((1.0, 1.0));
    }
    spec
}

#[test]
fn filters_apply_before_the_limit() {
    let mut spec = probes("zip", "z", 60);
    spec.types[2].requires_geometry = Some(false);
    let places = probes("place", "p", 5);
    spec.areas.extend(places.areas);
    spec.names.extend(places.names.into_iter().map(|mut name| {
        name.name = name.name.replace("Probeton", "Probeton Heights");
        name
    }));
    let (_dir, _catalog, snapshot) = open(&spec);
    let filter = Filter {
        types: vec!["place".into()],
        ..Filter::default()
    };
    let count = |limit, filter: &Filter| {
        snapshot
            .search_areas("Probeton", limit, filter)
            .unwrap()
            .len()
    };
    assert_eq!(count(Limit::Default, &filter), 5);
    assert_eq!(count(Limit::Default, &Filter::default()), 50);
    assert_eq!(count(Limit::None, &Filter::default()), 65);
    assert_eq!(count(Limit::At(5), &Filter::default()), 5);
}

#[test]
fn limit_applies_across_collections_not_per_collection() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "one", "r1", &probes("zip", "a", 40), true);
    complete(&catalog, "two", "r1", &probes("zip", "b", 40), true);
    let rows = catalog
        .snapshot()
        .unwrap()
        .search_areas("Probeton", Limit::Default, &Filter::default())
        .unwrap();
    let expected: Vec<String> = (0..25)
        .flat_map(|i| [format!("zip:a{i:02}"), format!("zip:b{i:02}")])
        .collect();
    assert_eq!(keys(&rows), expected);
}

#[test]
fn blank_query_is_invalid_argument() {
    let (_dir, _catalog, snapshot) = open(&named(&["One"]));
    for query in ["", "   "] {
        let error = snapshot
            .search_areas(query, Limit::Default, &Filter::default())
            .unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
        assert_eq!(error.to_string(), "query is required");
    }
    // Nothing to compare by, but a name could still start with it.
    assert_eq!(search(&snapshot, "--"), "");
}

/// What a search must return, worked out by scoring every name.
fn brute_force(names: &[(String, String)], query: &str) -> Vec<(String, f64)> {
    let mut best: BTreeMap<&str, (f64, &str)> = BTreeMap::new();
    for (key, name) in names {
        let score = similarity(name, query);
        if score < SIMILARITY_THRESHOLD && !name.to_lowercase().starts_with(&query.to_lowercase()) {
            continue;
        }
        let entry = best.entry(key).or_insert((score, name));
        if score > entry.0 || (score == entry.0 && name.as_str() < entry.1) {
            *entry = (score, name);
        }
    }
    let mut rows: Vec<_> = best.into_iter().collect();
    rows.sort_by(|a, b| {
        let ((a_key, (a_score, a_name)), (b_key, (b_score, b_name))) = (a, b);
        b_score
            .total_cmp(a_score)
            .then_with(|| a_name.cmp(b_name))
            .then_with(|| a_key.cmp(b_key))
    });
    rows.into_iter()
        .map(|(key, (score, _))| (key.to_string(), score))
        .collect()
}

fn found(snapshot: &Snapshot, query: &str) -> Vec<(String, f64)> {
    snapshot
        .search_areas(query, Limit::None, &Filter::default())
        .unwrap()
        .into_iter()
        .map(|row| (row.area_key, row.score.unwrap()))
        .collect()
}

#[test]
fn search_matches_brute_force() {
    let words = [
        "lake",
        "Lakeside",
        "city",
        "San",
        "são",
        "St.",
        "East-West",
        "O'Fallon",
        "É",
    ];
    let phrase = |range| {
        prop::collection::vec(prop::sample::select(words.to_vec()), range)
            .prop_map(|words| words.join(" "))
    };
    // A fixed set of names, chosen by a seeded generator.
    let mut runner = TestRunner::deterministic();
    let mut spec = Spec::empty();
    for i in 0..300 {
        let mut name = || phrase(1..4).new_tree(&mut runner).unwrap().current();
        let (official, alias) = (name(), name());
        let code = format!("{i:03}");
        spec.area("zip", &code, &official).centroid = Some((1.0, 1.0));
        spec.name("zip", &code, &alias, NameKind::Alias);
    }
    let names: Vec<(String, String)> = spec
        .names
        .iter()
        .map(|n| (n.area_key.clone(), n.name.clone()))
        .collect();
    let (_dir, _catalog, snapshot) = open(&spec);
    let query = prop_oneof![
        phrase(1..3),
        (phrase(1..3), 1usize..8).prop_map(|(text, n)| text.chars().take(n).collect()),
        "[a-zA-Z .%_]{1,6}",
    ]
    .prop_filter("not blank", |query: &String| !query.trim().is_empty());
    TestRunner::new(Config::with_cases(500))
        .run(&query, |query| {
            prop_assert_eq!(found(&snapshot, &query), brute_force(&names, &query));
            Ok(())
        })
        .unwrap();
}

#[test]
fn query_with_more_trigrams_than_one_statement_binds() {
    let word = |i: u32| -> String {
        [i / 676, i / 26 % 26, i % 26]
            .iter()
            .map(|d| char::from(b'a' + *d as u8))
            .collect()
    };
    // Consecutive codes share beginnings, so spread them out.
    let words: Vec<String> = (0..700).map(|i| word(i * 25 % 17_576)).collect();
    let query = words.join(" ");
    let grams = geogenius::trigram::trigrams(&query).len();
    assert!(grams > 1_500, "{grams}");
    let half = words[..400].join(" ");
    let spec = named(&[&query, &half, &words[0], "elsewhere"]);
    let names: Vec<(String, String)> = spec
        .names
        .iter()
        .map(|n| (n.area_key.clone(), n.name.clone()))
        .collect();
    let (_dir, _catalog, snapshot) = open(&spec);
    let rows = found(&snapshot, &query);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows, brute_force(&names, &query));
}
