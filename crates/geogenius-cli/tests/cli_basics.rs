mod support;

use support::{Ran, Site, bare, execute, library, library::fixture::demo};

const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

#[test]
fn help_lists_every_command() {
    let help = Ran::of(bare().arg("--help").output().unwrap()).exits(0);
    for command in [
        "import",
        "retry",
        "status",
        "publish",
        "rollback",
        "retire",
        "gc",
        "cache",
        "artifacts",
        "check",
        "query",
    ] {
        let listed = help
            .out
            .lines()
            .any(|line| line.trim_start().starts_with(&format!("{command} ")));
        assert!(listed, "{command} is not in: {}", help.out);
    }
}

#[test]
fn missing_root_is_a_usage_error() {
    Ran::of(bare().arg("check").output().unwrap())
        .exits(2)
        .complains("--root")
        .complains("GEOGENIUS_ROOT");
}

#[test]
fn check_on_fresh_root_passes_and_creates_it() {
    let site = Site::new();
    site.run("check").exits(0).says("SQLite 3.");
    assert!(site.root().join("registry.db").is_file());
    // Nothing is left of the attempts to write.
    let left = site.everything();
    assert!(
        !left
            .iter()
            .any(|(path, ..)| path.to_str().unwrap().contains(".check-"))
    );
}

#[test]
fn check_reports_unwritable_cache() {
    let site = Site::new();
    let blocked = site.dir.path().join("a-file");
    std::fs::write(&blocked, "").unwrap();
    let mut command = site.command("check --cache");
    Ran::of(command.arg(blocked.join("cache")).output().unwrap())
        .exits(1)
        .complains("a-file");
}

#[cfg(unix)]
#[test]
fn check_reports_a_cache_that_became_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let site = Site::new();
    site.run("check").exits(0);
    let cache = site.root().join("cache");
    let allow = |mode| std::fs::set_permissions(&cache, PermissionsExt::from_mode(mode)).unwrap();
    allow(0o555);
    let ran = site.run("check");
    allow(0o755);
    ran.exits(1)
        .says(&format!("problem: cannot write to {}", cache.display()))
        .complains("problems found: 1");
}

#[cfg(unix)]
#[test]
fn check_looks_at_the_directories_inside_too() {
    use std::os::unix::fs::PermissionsExt;
    let site = Site::new();
    site.publish("r1");
    let inside = ["data", "work", "locks", "cache/sha256"].map(|name| site.root().join(name));
    let allow = |mode| {
        for dir in &inside {
            std::fs::set_permissions(dir, PermissionsExt::from_mode(mode)).unwrap();
        }
    };
    allow(0o555);
    let ran = site.run("check --json");
    allow(0o755);
    let report = ran.exits(1).json();
    assert_eq!(report["root_writable"], false);
    assert_eq!(report["cache_writable"], false);
    assert_eq!(report["problems"].as_array().unwrap().len(), inside.len());
}

#[test]
fn check_reports_release_files_that_cannot_be_used() {
    let site = Site::new();
    site.serve(&demo(), &["good", "newer", "gone"]);
    let file = |release: &str| {
        let run_id = site.release(release).run_id.unwrap();
        site.catalog().layout().data_path(&run_id)
    };
    execute(&file("newer"), "PRAGMA user_version = 99");
    std::fs::remove_file(file("gone")).unwrap();
    let ran = site.run("check --json").exits(1);
    let report = ran.json();
    assert_eq!(report["releases_ok"][0]["release_key"], "good");
    assert_eq!(report["releases_ok"].as_array().unwrap().len(), 1);
    let problems = report["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 2);
    let gone = problems[0].as_str().unwrap();
    assert!(gone.starts_with("release demo/gone: ") && gone.ends_with(" is missing"));
    assert_eq!(
        problems[1],
        "release demo/newer: unsupported format version 99 (supported 1)"
    );
}

#[test]
fn check_json_is_one_document_with_the_report_and_providers() {
    let report = Site::new().run("check --json").exits(0).json();
    assert_eq!(report["root_writable"], true);
    assert_eq!(report["problems"], serde_json::json!([]));
    let providers = [
        "census_tiger",
        "csv",
        "geojson",
        "shapefile",
        "simplemaps",
        "zillow_neighborhoods",
    ];
    assert_eq!(report["providers"], serde_json::json!(providers));
}

#[test]
fn cache_add_stores_by_digest_and_prints_it() {
    let site = Site::new();
    let file = site.dir.path().join("hello.txt");
    std::fs::write(&file, "hello").unwrap();
    for _ in 0..2 {
        let ran = Ran::of(site.command("cache add").arg(&file).output().unwrap()).exits(0);
        assert_eq!(ran.out, format!("{HELLO}  5  {}\n", file.display()));
        let object = site.root().join("cache/sha256").join(HELLO);
        assert_eq!(std::fs::read_to_string(object).unwrap(), "hello");
    }
    let other = site.dir.path().join("other");
    let mut command = site.command("cache add --cache");
    let ran = Ran::of(command.arg(&other).arg(&file).output().unwrap()).exits(0);
    ran.says(HELLO);
    assert!(other.join("sha256").join(HELLO).is_file());
}

#[test]
fn reading_commands_use_the_cache_and_an_absolute_root() {
    let site = Site::new();
    site.publish("r1");
    let moved = site.dir.path().join("moved");
    std::fs::rename(site.root().join("cache"), &moved).unwrap();
    let mut command = site.command("artifacts --collection demo --json --cache");
    let artifacts = Ran::of(command.arg(&moved).output().unwrap()).exits(0);
    let artifact = &artifacts.json()[0];
    assert_eq!(artifact["present"], true);
    let path = std::path::Path::new(artifact["path"].as_str().unwrap());
    assert!(path.starts_with(&moved), "{}", path.display());

    let mut command = bare();
    command.current_dir(site.dir.path());
    command.args([
        "--root",
        "root",
        "artifacts",
        "--collection",
        "demo",
        "--json",
    ]);
    let artifacts = Ran::of(command.output().unwrap()).exits(0).json();
    let path = std::path::Path::new(artifacts[0]["path"].as_str().unwrap());
    assert!(path.is_absolute(), "{}", path.display());
}

#[test]
fn check_leaves_retired_and_unfinished_releases_out() {
    let site = Site::new();
    site.serve(&demo(), &["r1", "r2"]);
    site.run("retire --collection demo --keep 1 --yes").exits(0);
    let catalog = geogenius::catalog::Catalog::open(site.root()).unwrap();
    let _importing = catalog
        .begin_run(&library::fixture::candidate("demo", "r3", &demo()))
        .unwrap();
    let report = site.run("check --json").exits(0).json();
    let ok = report["releases_ok"].as_array().unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0]["release_key"], "r2");
}

/// As `geogenius ... | head` does.
#[cfg(unix)]
#[test]
fn a_reader_that_has_seen_enough_is_not_an_error() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut command = bare();
    let ran = command.arg("--root").arg("nowhere").arg("--help");
    assert!(ran.stdout(writer).status().unwrap().success());
    let site = Site::new();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let ran = Ran::of(site.command("check").stdout(writer).output().unwrap());
    assert_eq!(ran.exits(0).err, "");
}

#[test]
fn cache_add_of_a_missing_file_exits_1() {
    let site = Site::new();
    site.run("cache add no-such-file")
        .exits(1)
        .complains("no-such-file: ");
    // The others are added all the same.
    let file = site.dir.path().join("hello.txt");
    std::fs::write(&file, "hello").unwrap();
    let mut command = site.command("cache add no-such-file");
    Ran::of(command.arg(&file).output().unwrap())
        .exits(1)
        .says(HELLO);
}

#[test]
fn paths_with_spaces_and_unicode() {
    let site = Site::new();
    site.good("r1");
    let (root, manifests) = (
        site.dir.path().join("gé o root"),
        site.dir.path().join("m a"),
    );
    std::fs::rename(site.root(), &root).unwrap();
    std::fs::rename(site.manifests(), &manifests).unwrap();
    let mut command = bare();
    command
        .arg("--root")
        .arg(&root)
        .arg("--manifests")
        .arg(&manifests);
    command.args(["import", "--collection", "demo", "--release", "r1"]);
    Ran::of(command.output().unwrap()).exits(0);
    assert!(root.join("registry.db").is_file());
}

#[test]
fn env_vars_supply_flags_and_flags_win() {
    let site = Site::new();
    site.good("r1");
    let elsewhere = site.dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let cache = site.dir.path().join("moved");
    std::fs::rename(site.root().join("cache"), &cache).unwrap();
    let command = |release: &str| {
        let mut command = bare();
        command
            .env("GEOGENIUS_ROOT", site.root())
            .env(
                "GEOGENIUS_MANIFESTS",
                std::env::join_paths([&elsewhere, &site.manifests()]).unwrap(),
            )
            .env("GEOGENIUS_CACHE", &cache)
            .args(["import", "--collection", "demo", "--release", release]);
        command
    };
    Ran::of(command("r1").output().unwrap()).exits(0);
    assert_eq!(site.catalog().runs(None).unwrap().len(), 1);

    let mut flagged = command("r1");
    flagged.arg("--manifests").arg(&elsewhere);
    let ran = Ran::of(flagged.output().unwrap()).exits(1);
    assert!(!ran.err.contains(site.manifests().to_str().unwrap()));
    let mut flagged = command("r1");
    flagged.arg("--root").arg(site.dir.path().join("other"));
    Ran::of(flagged.output().unwrap()).exits(0);
    assert!(site.dir.path().join("other/registry.db").is_file());
}

#[test]
fn verbose_logs_to_stderr() {
    let site = Site::new();
    site.good("r1");
    let ran = site.run("import --collection demo --release r1 --json -v");
    let ran = ran.exits(0).complains("geogenius");
    assert_eq!(ran.json()["status"], "completed");
}

/// Every command of the guide, as it is written there.
#[test]
fn getting_started_works() {
    let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let guide = std::fs::read_to_string(repository.join("docs/guide/getting-started.md")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("geo");
    let mut printed = Vec::new();
    for line in guide
        .lines()
        .filter(|line| line.starts_with("geogenius --root geo"))
    {
        // Only the search has an argument in quotes, and it is the last.
        let (words, quoted) = line.split_once(" \"").unwrap_or((line, ""));
        let mut command = bare();
        command.current_dir(&repository).arg("--root").arg(&root);
        command.args(words.split(' ').skip(3));
        if !quoted.is_empty() {
            command.arg(quoted.trim_end_matches('"'));
        }
        printed.push(Ran::of(command.output().unwrap()).exits(0));
    }
    assert_eq!(printed.len(), 8);
    let keys = |ran: &Ran| -> Vec<String> {
        let areas = ran.json();
        let key = |area: &serde_json::Value| area["area_key"].as_str().unwrap().to_string();
        areas.as_array().unwrap().iter().map(key).collect()
    };
    assert_eq!(keys(&printed[5]), ["demo:district:d-2"]);
    assert_eq!(keys(&printed[6])[0], "demo:district:d-2");
    assert_eq!(
        keys(&printed[7]),
        ["demo:district:d-1", "demo:district:d-3"]
    );
}
