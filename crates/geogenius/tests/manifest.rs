use geogenius::Error;
use geogenius::catalog::Catalog;
use geogenius::manifest::{Artifact, Manifest, Source};
use geogenius::provider::{
    ArtifactRead, Emit, Normalized, Provider, ProviderError, ProviderRegistry, StageContext,
    StagedRow,
};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

type Log = Arc<Mutex<Vec<String>>>;

/// A provider that only checks manifests, and notes when it is asked to.
#[derive(Default)]
struct Checks {
    name: &'static str,
    required: &'static [&'static str],
    options_error: Option<&'static str>,
    manifest_error: Option<&'static str>,
    log: Log,
}

impl Checks {
    fn note(&self, what: &str, error: Option<&str>) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("{} {what}", self.name));
        error.map_or(Ok(()), |error| Err(error.into()))
    }
}

impl Provider for Checks {
    fn required_options(&self) -> &'static [&'static str] {
        self.required
    }

    fn validate_options(&self, _: &Map<String, Value>) -> Result<(), String> {
        self.note("options", self.options_error)
    }

    fn validate_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        assert!(!manifest.sources().is_empty());
        self.note("manifest", self.manifest_error)
    }

    fn stage(
        &self,
        _: &Manifest,
        _: &Artifact,
        _: &mut dyn ArtifactRead,
        _: &mut dyn Emit,
        _: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        Ok(())
    }

    fn normalize(&self, _: &Manifest, _: &StagedRow) -> Result<Normalized, ProviderError> {
        Ok(Normalized::Skip)
    }
}

fn registry() -> ProviderRegistry {
    let mut registry = ProviderRegistry::new();
    let geojson = Checks {
        required: &["code_property"],
        ..Checks::default()
    };
    registry.register("geojson", Arc::new(geojson));
    for name in ["simplemaps", "census_tiger", "zillow_neighborhoods"] {
        registry.register(name, Arc::new(Checks::default()));
    }
    registry
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/manifests")
}

fn load(collection: &str, release: &str) -> Manifest {
    Manifest::load(collection, release, &[fixtures()], &registry()).unwrap()
}

fn demo() -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join("demo/2026-01.json")).unwrap())
        .unwrap()
}

/// `demo` with one value replaced, or removed when the new one is `None`.
fn with(pointer: &str, new: Option<Value>) -> Value {
    let mut document = demo();
    let (parent, field) = pointer.rsplit_once('/').unwrap();
    let parent = document.pointer_mut(parent).unwrap();
    let parent = parent.as_object_mut().unwrap();
    match new {
        Some(value) => parent.insert(field.into(), value),
        None => parent.remove(field),
    };
    document
}

fn reason_of(document: Value) -> String {
    match Manifest::from_value(document.clone(), &registry()) {
        Err(Error::Manifest { path: None, reason }) => {
            // Text goes through the same checks.
            let text = Manifest::from_json(&document.to_string(), &registry()).unwrap_err();
            assert_eq!(text.to_string(), format!("manifest: {reason}"));
            reason
        }
        other => panic!("{document}: {other:?}"),
    }
}

fn accepted(document: Value) -> Manifest {
    Manifest::from_value(document, &registry()).unwrap()
}

const SOURCE: &str = "/sources/0";
const ARTIFACT: &str = "/sources/0/artifacts/0";

fn at(parent: &str, field: &str) -> String {
    format!("{parent}/{field}")
}

#[test]
fn loads_a_valid_manifest_and_round_trips() {
    let manifest = load("demo", "2026-01");
    assert_eq!(
        (
            manifest.collection(),
            manifest.release(),
            manifest.provider()
        ),
        ("demo", "2026-01", "geojson")
    );
    assert_eq!(manifest.collection_name(), Some("Demo"));
    assert_eq!(manifest.description(), None);
    assert!(manifest.requires_geometry());
    assert_eq!(manifest.source_date(), Some("2026-01-15"));
    assert_eq!(manifest.authorities()[0].name, "Demo Operations");
    assert_eq!(manifest.area_types()[0].rank, 100);
    assert_eq!(manifest.options()["code_property"], "territory_id");
    let (source, artifact) = manifest.artifact("territories.geojson").unwrap();
    assert_eq!(source.source_key, "demo:territories");
    assert_eq!(source.provider, "geojson");
    assert_eq!((artifact.bytes, artifact.required), (4096, true));
    assert!(!artifact.operator_supplied);
    assert!(manifest.artifact("nope").is_none());

    let again = Manifest::from_json(&manifest.to_json(), &registry()).unwrap();
    assert_eq!(again.to_json(), manifest.to_json());
    assert_eq!(again.sha256(), manifest.sha256());
    assert_eq!(manifest.sha256().len(), 64);
}

#[test]
fn production_shaped_manifests_load() {
    let locations = load("us_locations", "synthetic");
    let providers: Vec<_> = locations
        .sources()
        .iter()
        .map(|s| s.provider.as_str())
        .collect();
    assert_eq!(providers[..4], ["census_tiger"; 4]);
    assert_eq!(providers[4..], ["simplemaps"; 2]);
    assert_eq!(locations.sources()[0].source_key, "census:tiger2025_state");
    let stated: Vec<_> = locations
        .area_types()
        .iter()
        .map(|t| t.requires_geometry)
        .collect();
    assert_eq!(stated.iter().filter(|r| r.is_none()).count(), 2);
    let (_, cities) = locations.artifact("uscities").unwrap();
    assert!(cities.operator_supplied && cities.url.is_none());
    assert_eq!(
        cities.cache_key.as_deref(),
        Some("us_locations/synthetic/uscities.csv")
    );
    let neighborhoods = load("us_neighborhoods", "synthetic");
    assert!(neighborhoods.options().is_empty());
}

#[test]
fn required_text_is_named_when_missing_blank_or_of_another_type() {
    for (parent, field) in [
        ("", "provider"),
        ("", "collection"),
        ("", "release"),
        (SOURCE, "source_key"),
        (SOURCE, "license"),
        (SOURCE, "release_key"),
        (ARTIFACT, "logical_name"),
        (ARTIFACT, "format"),
        (ARTIFACT, "sha256"),
    ] {
        let at = at(parent, field);
        let missing = format!("{field} is required");
        assert_eq!(reason_of(with(&at, None)), missing);
        assert_eq!(reason_of(with(&at, Some(Value::Null))), missing);
        for blank in ["", "  "] {
            let reason = reason_of(with(&at, Some(json!(blank))));
            assert_eq!(reason, format!("{field} must not be blank"));
        }
        let reason = reason_of(with(&at, Some(json!(7))));
        assert_eq!(reason, format!("{field} must be a string, got: 7"));
    }
}

#[test]
fn lists_must_be_there_and_not_empty() {
    for (parent, field) in [("", "sources"), ("", "authorities"), (SOURCE, "artifacts")] {
        let at = at(parent, field);
        assert_eq!(reason_of(with(&at, None)), format!("{field} is required"));
        let empty = reason_of(with(&at, Some(json!([]))));
        assert_eq!(empty, format!("{field} must be a non-empty list"));
        let object = reason_of(with(&at, Some(json!({"key": "x"}))));
        assert_eq!(
            object,
            format!("{field} must be a list, got: {{\"key\":\"x\"}}")
        );
        let text = reason_of(with(&at, Some(json!(["x"]))));
        assert_eq!(text, format!("{field} entry must be an object, got: \"x\""));
    }
    assert!(reason_of(json!([])).starts_with("manifest must decode to a JSON object"));
    let broken = Manifest::from_json("{", &registry()).unwrap_err();
    assert!(broken.to_string().starts_with("manifest: invalid JSON: "));
}

#[test]
fn absent_options_is_an_empty_object() {
    let mut document = with("/options", None);
    document["provider"] = json!("simplemaps");
    assert!(accepted(document).options().is_empty());
}

#[test]
fn explicit_null_options_is_refused() {
    let reason = reason_of(with("/options", Some(Value::Null)));
    assert_eq!(reason, "options must be a map, got: null");
}

#[test]
fn omitted_and_false_requires_geometry_round_trip_differently() {
    let typed = |requires: &str| {
        let entry: serde_json::Result<Value> =
            serde_json::from_str(&format!(r#"{{"key":"t","rank":1{requires}}}"#));
        accepted(with("/area_types", Some(json!([entry.unwrap()]))))
    };
    let (omitted, stated) = (typed(""), typed(r#","requires_geometry":false"#));
    assert_eq!(omitted.area_types()[0].requires_geometry, None);
    assert_eq!(stated.area_types()[0].requires_geometry, Some(false));
    assert!(
        omitted
            .to_json()
            .contains(r#""area_types":[{"key":"t","rank":1}]"#)
    );
    assert!(
        stated
            .to_json()
            .contains(r#"{"key":"t","rank":1,"requires_geometry":false}"#)
    );
    assert_ne!(omitted.sha256(), stated.sha256());
}

#[test]
fn names_that_become_paths_are_validated() {
    for field in ["/collection", "/release", &at(ARTIFACT, "logical_name")] {
        let name = field.rsplit('/').next().unwrap();
        for wrong in ["US", "../x", "/x", ".x", "a b", "a/b", "a\\b"] {
            let reason = reason_of(with(field, Some(json!(wrong))));
            assert!(
                reason.starts_with(&format!("{name} {wrong:?} is not a valid name")),
                "{reason}"
            );
        }
    }
}

#[test]
fn load_refuses_a_manifest_of_another_release() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("demo")).unwrap();
    let path = dir.path().join("demo").join("r2.json");
    let mut document = with("/collection", Some(json!("other")));
    for (collection, release) in [("other", "r2"), ("demo", "r1")] {
        document["collection"] = json!(collection);
        document["release"] = json!(release);
        std::fs::write(&path, document.to_string()).unwrap();
        let error = Manifest::load("demo", "r2", &[dir.path().into()], &registry()).unwrap_err();
        let expected = format!("it describes {collection}/{release}, not demo/r2");
        assert!(error.to_string().contains(&expected), "{error}");
    }
}

#[test]
fn a_url_with_credentials_is_refused_without_repeating_them() {
    for url in [
        "https://me:hunter2@host/f",
        "https://token@host",
        "ftp://a:hunter2@h?x",
        "https:\\\\me:hunter2@h",
        "https:me:hunter2@h",
    ] {
        let reason = reason_of(with(&at(ARTIFACT, "url"), Some(json!(url))));
        assert_eq!(reason, "url must not contain a user name or password");
        let mut both = with(&at(ARTIFACT, "url"), Some(json!(url)));
        both["sources"][0]["artifacts"][0]["operator_supplied"] = json!(true);
        assert!(!reason_of(both).contains("hunter2"));
    }
    with_valid_url("https://host/a@b?c=@d");
}

fn with_valid_url(url: &str) {
    let document = with(&at(ARTIFACT, "url"), Some(json!(url)));
    Manifest::from_value(document, &registry()).unwrap();
}

#[test]
fn windows_device_names_are_refused_by_load_on_every_platform() {
    for (collection, release) in [("con", "2026-01"), ("demo", "nul"), ("demo", "com1.x")] {
        let error = Manifest::load(collection, release, &[fixtures()], &registry()).unwrap_err();
        assert!(
            error.to_string().contains("reserved device name"),
            "{error}"
        );
        assert!(matches!(error, Error::Manifest { path: None, .. }));
    }
}

#[test]
fn sha256_must_be_64_lower_hex() {
    for wrong in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
    ] {
        let reason = reason_of(with(&at(ARTIFACT, "sha256"), Some(json!(wrong))));
        assert!(
            reason.starts_with(&format!("sha256 {wrong:?} does not match")),
            "{reason}"
        );
    }
}

#[test]
fn bytes_must_be_a_positive_integer_within_i64() {
    for wrong in ["0", "-1", "1.5", "1.0", "9223372036854775808", "\"5\""] {
        let value: Value = serde_json::from_str(wrong).unwrap();
        let reason = reason_of(with(&at(ARTIFACT, "bytes"), Some(value)));
        assert_eq!(
            reason,
            format!("bytes must be a positive integer, got: {wrong}")
        );
    }
    let most = accepted(with(&at(ARTIFACT, "bytes"), Some(json!(i64::MAX))));
    assert_eq!(most.sources()[0].artifacts[0].bytes, i64::MAX);
}

#[test]
fn artifact_needs_exactly_one_location() {
    let expected = "operator_supplied must be true with no url, or false with a url present";
    let both = with(&at(ARTIFACT, "operator_supplied"), Some(json!(true)));
    assert!(reason_of(both.clone()).starts_with(expected));
    assert!(reason_of(with(&at(ARTIFACT, "url"), None)).starts_with(expected));
    let mut supplied = both;
    supplied.pointer_mut(ARTIFACT).unwrap()["url"] = Value::Null;
    assert!(accepted(supplied).sources()[0].artifacts[0].operator_supplied);
}

#[test]
fn duplicate_logical_name_across_sources_is_refused() {
    let mut document = demo();
    let mut second = document["sources"][0].clone();
    second["source_key"] = json!("demo:second");
    document["sources"].as_array_mut().unwrap().push(second);
    assert_eq!(
        reason_of(document),
        "logical_name territories.geojson is used by more than one artifact in this release"
    );
}

#[test]
fn authorities_and_area_types_name_their_list() {
    let authority = |entry: Value| reason_of(with("/authorities", Some(json!([entry]))));
    assert_eq!(
        authority(json!({"name": "D"})),
        "authorities entry key is required"
    );
    assert_eq!(
        authority(json!({"key": "d"})),
        "authorities entry name is required"
    );
    assert_eq!(
        authority(json!({"key": 1, "name": "D"})),
        "authorities entry key must be a string, got: 1"
    );
    let area_type = |entry: Value| reason_of(with("/area_types", Some(json!([entry]))));
    assert_eq!(
        area_type(json!({"rank": 1})),
        "area_types entry key is required"
    );
    assert_eq!(
        area_type(json!({"key": "a"})),
        "area_types entry rank is required"
    );
    for wrong in [json!("10"), json!(0), json!(1.5)] {
        assert_eq!(
            area_type(json!({"key": "a", "rank": wrong})),
            format!("area_types entry rank must be a positive integer, got: {wrong}")
        );
    }
    for wrong in [json!("true"), json!(1), Value::Null, json!({}), json!([])] {
        assert_eq!(
            area_type(json!({"key": "a", "rank": 1, "requires_geometry": wrong})),
            format!("area_types entry requires_geometry must be a boolean, got: {wrong}")
        );
    }
    // Keys that the release file would refuse, long after the downloads.
    assert!(authority(json!({"key": "A b", "name": "D"})).starts_with("authorities entry key A b"));
    assert!(area_type(json!({"key": "A", "rank": 1})).starts_with("area_types entry key A"));
    assert!(area_type(json!({"key": "a", "rank": 2147483648u32})).ends_with("is too large"));
}

#[test]
fn authorities_keep_their_order_and_area_types_may_be_empty() {
    let authorities = json!([{"key": "z", "name": "Z"}, {"key": "a", "name": "A"}]);
    let manifest = accepted(with("/authorities", Some(authorities)));
    let keys: Vec<_> = manifest
        .authorities()
        .iter()
        .map(|a| a.key.as_str())
        .collect();
    assert_eq!(keys, ["z", "a"]);
    for empty in [None, Some(json!([]))] {
        assert!(accepted(with("/area_types", empty)).area_types().is_empty());
    }
    let null = reason_of(with("/area_types", Some(Value::Null)));
    assert_eq!(null, "area_types must be a list, got: null");
    // The first wrong entry is the one reported.
    let mixed = json!([{"key": "a", "rank": 1}, {"key": "b"}, {"rank": 1}]);
    let reason = reason_of(with("/area_types", Some(mixed)));
    assert_eq!(reason, "area_types entry rank is required");
}

#[test]
fn a_source_may_name_its_own_provider() {
    let own = at(SOURCE, "provider");
    let manifest = accepted(with(&own, Some(json!("simplemaps"))));
    assert_eq!(manifest.sources()[0].provider, "simplemaps");
    assert_eq!(manifest.provider(), "geojson");
    // One that names none gets the release's, also in the document.
    let inherited: Value = serde_json::from_str(&accepted(demo()).to_json()).unwrap();
    assert_eq!(inherited["sources"][0]["provider"], "geojson");
    assert_eq!(
        reason_of(with(&own, Some(json!("")))),
        "provider must not be blank"
    );
    let number = reason_of(with(&own, Some(json!(3))));
    assert_eq!(number, "provider must be a string, got: 3");
}

#[test]
fn unknown_provider_is_named() {
    for field in ["/provider", &at(SOURCE, "provider")] {
        assert_eq!(
            reason_of(with(field, Some(json!("nope")))),
            "provider \"nope\" is not a known provider; known providers are \
             census_tiger, geojson, simplemaps, zillow_neighborhoods"
        );
    }
}

#[test]
fn missing_required_option_names_key_and_provider() {
    let expected = "options is missing required key \"code_property\" for provider \"geojson\"";
    assert_eq!(reason_of(with("/options", Some(json!({})))), expected);
    // Also when only a source names the provider.
    let mut document = with("/options", None);
    document["provider"] = json!("simplemaps");
    document["sources"][0]["provider"] = json!("geojson");
    assert_eq!(reason_of(document), expected);
}

#[test]
fn every_named_provider_validates_options_then_manifest() {
    let run = |first: Checks, second: Checks| {
        let log = Log::default();
        let mut registry = ProviderRegistry::new();
        for (name, checks) in [("first", first), ("second", second)] {
            let checks = Checks {
                name,
                log: log.clone(),
                ..checks
            };
            registry.register(name, Arc::new(checks));
        }
        let mut document = demo();
        document["provider"] = json!("first");
        let mut other = document["sources"][0].clone();
        other["provider"] = json!("second");
        other["artifacts"][0]["logical_name"] = json!("other");
        let mut third = other.clone();
        third["artifacts"][0]["logical_name"] = json!("third");
        let sources = document["sources"].as_array_mut().unwrap();
        sources.extend([other, third]);
        let result = Manifest::from_value(document, &registry);
        let log = log.lock().unwrap().join(", ");
        (result.err().map(|error| error.to_string()), log)
    };
    let fine = Checks::default;
    assert_eq!(
        run(fine(), fine()),
        (
            None,
            "first options, second options, first manifest, second manifest".into()
        )
    );
    let options_error = Some("bad option");
    let (error, log) = run(
        fine(),
        Checks {
            options_error,
            ..fine()
        },
    );
    assert_eq!(error.as_deref(), Some("manifest: bad option"));
    assert_eq!(log, "first options, second options");
    let manifest_error = Some("bad manifest");
    let (error, _) = run(
        fine(),
        Checks {
            manifest_error,
            ..fine()
        },
    );
    assert_eq!(error.as_deref(), Some("manifest: bad manifest"));
    // A missing key is reported before a malformed option.
    let (error, log) = run(
        Checks {
            required: &["key"],
            options_error,
            ..fine()
        },
        fine(),
    );
    assert!(error.unwrap().contains("missing required key \"key\""));
    assert_eq!(log, "");
}

#[test]
fn source_date_must_be_iso_date() {
    for field in ["/source_date", &at(SOURCE, "source_date")] {
        for wrong in [
            "2026-1-5",
            "2026-02-30",
            "20260105",
            "+2026-01-05",
            "2026-01-05T00:00:00Z",
        ] {
            let reason = reason_of(with(field, Some(json!(wrong))));
            assert!(
                reason.starts_with(&format!("source_date {wrong:?} is not")),
                "{reason}"
            );
        }
        let reason = reason_of(with(field, Some(json!(2026))));
        assert_eq!(reason, "source_date must be a string, got: 2026");
        accepted(with(field, None));
    }
    assert_eq!(accepted(with("/source_date", None)).source_date(), None);
}

#[test]
fn members_must_be_non_empty_strings() {
    let members = at(ARTIFACT, "members");
    for wrong in [json!("a.shp"), json!(["a.shp", ""]), json!([1]), json!({})] {
        assert_eq!(
            reason_of(with(&members, Some(wrong.clone()))),
            format!("members must be a list of non-empty strings, got: {wrong}")
        );
    }
    for none in [None, Some(Value::Null)] {
        let manifest = accepted(with(&members, none));
        assert!(manifest.sources()[0].artifacts[0].members.is_empty());
    }
}

#[test]
fn cache_key_is_validated_and_round_tripped() {
    let key = at(ARTIFACT, "cache_key");
    for wrong in [
        "../x", "/x", "a//b", "a/.b", "a/..", "a b", "-a", "", "a\\b",
    ] {
        let reason = reason_of(with(&key, Some(json!(wrong))));
        assert!(
            reason.starts_with(&format!("cache_key {wrong:?} is invalid")),
            "{reason}"
        );
    }
    let number = reason_of(with(&key, Some(json!(1))));
    assert_eq!(number, "cache_key must be a string, got: 1");
    let valid = "us:Data/2025-09/_x.csv";
    let manifest = accepted(with(&key, Some(json!(valid))));
    let again = Manifest::from_json(&manifest.to_json(), &registry()).unwrap();
    assert_eq!(
        again.sources()[0].artifacts[0].cache_key.as_deref(),
        Some(valid)
    );
}

#[test]
fn load_searches_in_order_and_says_where() {
    let dirs = [
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    ];
    for (dir, name) in dirs[1..].iter().zip(["Second", "Third"]) {
        std::fs::create_dir(dir.path().join("demo")).unwrap();
        let mut document = with("/collection_name", Some(json!(name)));
        document["release"] = json!("r1");
        std::fs::write(dir.path().join("demo/r1.json"), document.to_string()).unwrap();
    }
    let paths: Vec<PathBuf> = dirs.iter().map(|dir| dir.path().to_path_buf()).collect();
    let found = Manifest::load("demo", "r1", &paths, &registry()).unwrap();
    assert_eq!(found.collection_name(), Some("Second"));

    let Err(Error::Manifest { path, reason }) = Manifest::load("demo", "r2", &paths, &registry())
    else {
        panic!("must not be found");
    };
    assert_eq!(path, Some(paths[0].join("demo").join("r2.json")));
    assert!(reason.starts_with("no manifest for collection \"demo\" release \"r2\""));
    for path in &paths {
        assert!(reason.contains(&path.display().to_string()), "{reason}");
    }

    let file = paths[1].join("demo").join("r1.json");
    for (text, expected) in [("{", "invalid JSON"), ("{}", "collection is required")] {
        std::fs::write(&file, text).unwrap();
        let error = Manifest::load("demo", "r1", &paths, &registry()).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with(&format!("manifest {}: {expected}", file.display()))
        );
        assert!(matches!(error, Error::Manifest { path: Some(path), .. } if path == file));
    }
}

#[test]
fn path_traversal_is_refused_before_touching_disk() {
    let dir = TempDir::new().unwrap();
    let inner = dir.path().join("manifests");
    std::fs::create_dir_all(inner.join("demo")).unwrap();
    // Just where joining the names without a check would look.
    std::fs::write(dir.path().join("bait.json"), demo().to_string()).unwrap();
    for (collection, release) in [("..", "bait"), ("demo", "../../bait"), ("/", "bait")] {
        let error = Manifest::load(
            collection,
            release,
            std::slice::from_ref(&inner),
            &registry(),
        );
        match error {
            Err(Error::Manifest { path: None, reason }) => {
                assert!(reason.contains("is not a valid name"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn canonical_json_does_not_depend_on_key_order_or_number_spelling() {
    let one = r#"{"code_property": "id", "x": {"b": 1.50, "a": [2, 1]}}"#;
    let two = r#"{"x": {"a": [2, 1], "b": 1.5}, "code_property": "id"}"#;
    let read = |options: &str| {
        let text = demo().to_string();
        let old = demo()["options"].to_string();
        assert!(text.contains(&old));
        Manifest::from_json(&text.replace(&old, options), &registry()).unwrap()
    };
    assert_eq!(read(one).to_json(), read(two).to_json());
    assert_eq!(read(one).sha256(), read(two).sha256());
    assert_ne!(read(one).sha256(), load("demo", "2026-01").sha256());
}

#[test]
fn canonical_json_matches_elixirs_to_map_shape() {
    let digest = "a".repeat(64);
    let expected = [
        r#"{"area_types":[{"key":"territory","rank":100}],"#,
        r#""authorities":[{"key":"demo","name":"Demo Operations"}],"#,
        r#""collection":"demo","collection_name":"Demo","description":null,"#,
        r#""options":{"area_type":"territory","code_property":"territory_id","name_property":"name"},"#,
        r#""provider":"geojson","release":"2026-01","requires_geometry":true,"#,
        r#""source_date":"2026-01-15","sources":[{"artifacts":[{"bytes":4096,"format":"geojson","#,
        r#""logical_name":"territories.geojson","members":["territories.geojson"],"#,
        r#""operator_supplied":false,"required":true,"sha256":""#,
        &digest,
        r#"","url":"https://example.invalid/territories.geojson"}],"#,
        r#""attribution":"Demo Operations","license":"CC0-1.0","provider":"geojson","#,
        r#""release_key":"2026-01","source_date":"2026-01-10","source_key":"demo:territories"}]}"#,
    ]
    .concat();
    assert_eq!(load("demo", "2026-01").to_json(), expected);
}

#[test]
fn candidate_carries_the_definitions_and_is_accepted_by_a_catalog() {
    let manifest = load("us_locations", "synthetic");
    let candidate = manifest.candidate();
    assert_eq!(candidate.manifest_json, manifest.to_json());
    assert_eq!(candidate.manifest_sha256, manifest.sha256());
    assert_eq!(candidate.source_date.as_deref(), Some("2025-09-01"));
    assert_eq!(candidate.sources.len(), 6);
    let artifacts: usize = candidate.sources.iter().map(|s| s.artifacts.len()).sum();
    assert_eq!(artifacts, 7);
    let dir = TempDir::new().unwrap();
    let run = Catalog::open(dir.path())
        .unwrap()
        .begin_run(&candidate)
        .unwrap();
    assert_eq!(run.release_key(), "synthetic");
}

#[test]
fn narrowed_manifest_has_one_source_and_default_artifacts_answers_with_its_own() {
    let manifest = load("us_locations", "synthetic");
    let all: Vec<_> = manifest
        .artifacts_in_order()
        .into_iter()
        .map(|(source, artifact)| (source.source_key.as_str(), artifact.logical_name.as_str()))
        .collect();
    assert_eq!(all[0], ("census:tiger2025_county", "county"));
    assert!(all.is_sorted_by_key(|(_, logical_name)| *logical_name));
    let place = |source: &&Source| source.source_key == "census:tiger2025_place";
    let places = manifest.narrowed_to(manifest.sources().iter().find(place).unwrap());
    assert_eq!(places.sources().len(), 1);
    assert_eq!(
        Checks::default().artifacts(&places),
        ["place_01", "place_02"]
    );
    assert_eq!(places.options(), manifest.options());
}
