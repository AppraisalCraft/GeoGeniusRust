mod support;

use diesel::connection::SimpleConnection;
use geogenius::catalog::Catalog;
use geogenius::provider::testing::{TestLayer, TestRecord, write_shapefile_zip};
use serde_json::{Value, json};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use support::{Ran, Site, library, square, wait_for};

const IMPORT: &str = "import --collection demo --release r1";

/// A manifest whose download never ends, for as long as the listener exists.
fn stalled(site: &Site) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/areas", listener.local_addr().unwrap());
    let artifact = json!({
        "logical_name": "areas", "format": "geojson", "url": url,
        "sha256": "a".repeat(64), "bytes": 100,
    });
    site.write_manifest("r1", artifact);
    listener
}

/// An import in a process of its own that can be interrupted.
struct Importing(Option<Child>);

impl Importing {
    fn start(site: &Site, pause: Option<PathBuf>) -> Importing {
        let mut command = site.command(IMPORT);
        if let Some(file) = pause {
            command.env("GG_CLI_TEST_PAUSE_BEFORE_IMPORT", file);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let child = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Importing(Some(child.spawn().unwrap()))
    }

    /// Start, and wait until the import is downloading.
    fn downloading(site: &Site) -> Importing {
        let importing = Importing::start(site, None);
        wait_for("the download", || {
            let ran = site.run("status --json");
            ran.code == 0 && ran.json()[0]["runs"][0]["status"] == "downloading"
        });
        importing
    }

    fn interrupt(&self) {
        let id = self.0.as_ref().unwrap().id();
        #[cfg(unix)]
        {
            let id = id.to_string();
            let mut kill = std::process::Command::new("kill");
            assert!(kill.args(["-INT", &id]).status().unwrap().success());
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
            // SAFETY: it takes two numbers, and the group is the child's own.
            assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, id) }, 0);
        }
    }

    fn end(mut self) -> Ran {
        let child = self.0.as_mut().unwrap();
        wait_for("the import to end", || child.try_wait().unwrap().is_some());
        Ran::of(self.0.take().unwrap().wait_with_output().unwrap())
    }

    /// As when the machine loses power, except that the files are there.
    fn kill(mut self) {
        let mut child = self.0.take().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A release whose latest run failed.
fn failed() -> Site {
    let site = Site::new();
    let artifact = site.artifact("areas", "geojson", b"not JSON");
    site.write_manifest("r1", artifact);
    site.run(IMPORT).exits(1);
    site
}

/// Correct the manifest, as an operator would before trying again.
fn correct(site: &Site) {
    let artifact = site.artifact("areas", "geojson", &square("r1"));
    site.write_document("demo", "r1", |document| {
        document["sources"][0]["artifacts"] = json!([artifact]);
        // Other bytes are another release of the source.
        document["sources"][0]["release_key"] = json!("corrected");
    });
}

#[test]
fn import_runs_to_completion_and_prints_run_and_release_ids() {
    let site = Site::new();
    site.good("r1");
    let ran = site.run(IMPORT).exits(0);
    let run = site.catalog().run(&site.run_id()).unwrap().unwrap();
    ran.says(&run.id.to_string())
        .says(&run.release_id.to_string())
        .says("completed")
        .says("1 areas, not published")
        .says("publish --collection demo --release r1");
    assert_eq!(site.catalog().published_release("demo").unwrap(), None);
}

#[test]
fn import_json_reports_final_status_with_metrics() {
    let site = Site::new();
    site.good("r1");
    let report = site.run(&format!("{IMPORT} --json")).exits(0).json();
    assert_eq!(report["id"], site.run_id().to_string());
    assert_eq!(report["status"], "completed");
    assert_eq!(report["published"], false);
    assert_eq!(report["stage_metrics"]["verifying"]["area_count"], 1);
}

#[test]
fn import_publish_publishes() {
    let site = Site::new();
    site.good("r1");
    let ran = site.run(&format!("{IMPORT} --publish")).exits(0);
    ran.says("1 areas, published");
    let published = site.catalog().published_release("demo").unwrap().unwrap();
    assert_eq!(published.release_key, "r1");
}

#[test]
fn failed_import_exits_1_and_prints_phase_message_and_retry_hint() {
    let site = failed();
    let id = site.run_id();
    let ran = site.run(&format!("retry --run {id}")).exits(1);
    assert_eq!(ran.out, "");
    ran.complains("failed while staging: ")
        .complains(&format!("geogenius retry --run {}", site.run_id()));
    let report = site.run(&format!("retry --run {} --json", site.run_id()));
    let report = report.exits(1).json();
    assert_eq!(
        (&report["status"], &report["attempt"]),
        (&json!("failed"), &json!(3))
    );
}

#[test]
fn second_import_of_a_failed_release_exits_3_naming_the_run() {
    let site = failed();
    site.run(IMPORT)
        .exits(3)
        .complains(&format!("geogenius retry --run {}", site.run_id()));
}

#[test]
fn import_of_a_completed_release_exits_3_protected() {
    let site = Site::new();
    site.publish("r1");
    let registry = || std::fs::read(site.root().join("registry.db")).unwrap();
    let before = registry();
    site.run(IMPORT)
        .exits(3)
        .complains("the release is completed, published");
    assert!(registry() == before, "the registry changed");
}

#[test]
fn import_of_a_live_release_exits_3() {
    let site = Site::new();
    let _server = stalled(&site);
    let importing = Importing::downloading(&site);
    site.run(IMPORT).exits(3).complains("still working on this");
    importing.kill();
}

#[test]
fn retry_runs_a_new_attempt() {
    let site = failed();
    let first = site.run_id();
    correct(&site);
    site.run(&format!("retry --run {first} --publish"))
        .exits(0)
        .says("published");
    let runs = site.catalog().runs(None).unwrap();
    assert_eq!((runs.len(), runs[0].attempt), (2, 2));
}

#[test]
fn retry_loads_the_manifest_named_by_the_run() {
    let site = failed();
    let first = site.run_id();
    // It did not name the release, so only the run can tell which manifest this is.
    correct(&site);
    site.run(&format!("retry --run {first}")).exits(0);
    let artifacts = site.run("artifacts --collection demo --release r1 --json");
    let artifacts = artifacts.exits(0).json();
    assert_eq!(artifacts[0]["source_release_key"], "corrected");
}

#[cfg(unix)]
#[test]
fn retry_accepts_shapefile_mode() {
    let site = Site::new();
    let file = site.dir.path().join("areas.zip");
    let ring = vec![(0.0, 0.0), (0.0, 9.0), (9.0, 9.0), (9.0, 0.0), (0.0, 0.0)];
    let projected = TestLayer {
        stem: "areas".into(),
        fields: vec!["id".into()],
        records: vec![TestRecord {
            rings: vec![ring],
            values: vec!["001".into()],
            deleted: false,
        }],
        prj: Some(r#"PROJCS["Somewhere",UNIT["Meter",1.0]]"#.into()),
        ..TestLayer::default()
    };
    write_shapefile_zip(&file, &projected);
    let artifact = site.artifact("areas", "shapefile", &std::fs::read(&file).unwrap());
    site.write_document("demo", "r1", |document| {
        document["provider"] = json!("shapefile");
        document["sources"][0]["provider"] = json!("shapefile");
        document["sources"][0]["artifacts"] = json!([artifact]);
        document["options"]
            .as_object_mut()
            .unwrap()
            .remove("name_property");
    });
    site.run(IMPORT).exits(1).complains("PROJCS");

    let bin = site.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // The output is the last argument but one.
    let feature = r#"{"type":"Feature","properties":{"id":"001"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}"#;
    let script = format!("while [ $# -gt 2 ]; do shift; done\nprintf '%s\\n' '{feature}' > \"$1\"");
    let program = bin.join("ogr2ogr");
    // By another process: Linux runs no file that is open for writing, and what another test
    // starts could inherit one that this process has open.
    let written = std::process::Command::new("sh")
        .args([
            "-c",
            r#"printf '%s\n' '#!/bin/sh' "$1" > "$0" && chmod 755 "$0""#,
        ])
        .args([program.as_os_str(), script.as_ref()])
        .status();
    assert!(written.unwrap().success());
    let search = std::env::var_os("PATH").unwrap();
    let search = std::env::join_paths([bin].into_iter().chain(std::env::split_paths(&search)));
    let args = format!("retry --run {} --shapefile-mode ogr2ogr", site.run_id());
    let mut command = site.command(&args);
    Ran::of(command.env("PATH", search.unwrap()).output().unwrap())
        .exits(0)
        .says("1 areas");
}

#[test]
fn retry_of_an_unknown_run_exits_3_not_found() {
    let site = failed();
    site.run("retry --run 00000000-0000-4000-8000-000000000000")
        .exits(3)
        .complains("no such import run");
}

#[test]
fn retry_of_a_live_run_exits_3_not_failed() {
    let site = Site::new();
    let _server = stalled(&site);
    let importing = Importing::downloading(&site);
    site.run(&format!("retry --run {}", site.run_id()))
        .exits(3)
        .complains("the run has not failed");
    importing.kill();
}

#[test]
fn retry_of_an_abandoned_run_works_directly() {
    let site = Site::new();
    let _server = stalled(&site);
    Importing::downloading(&site).kill();
    let id = site.run_id();
    site.wait_until_free(&id);
    correct(&site);
    site.run(&format!("retry --run {id}")).exits(0);
}

#[test]
fn interrupt_cancels_cleanly() {
    let site = Site::new();
    let _server = stalled(&site);
    let importing = Importing::downloading(&site);
    importing.interrupt();
    importing
        .end()
        .exits(130)
        .complains("failed while downloading: cancelled");
    let id = site.run_id();
    let run = site
        .run(&format!("status --run {id} --json"))
        .exits(0)
        .json();
    assert_eq!(run["status"], "failed");
    assert_eq!(run["error"], "cancelled");
    assert!(site.is_let_go(&id));
    correct(&site);
    site.run(&format!("retry --run {id}")).exits(0);
}

// The command only waits for the test in a debug build.
#[cfg(debug_assertions)]
#[test]
fn interrupt_before_registration_is_not_lost() {
    let site = Site::new();
    let _server = stalled(&site);
    let go = site.dir.path().join("go");
    let mut importing = Importing::start(&site, Some(go.clone()));
    let line = |importing: &mut Importing| {
        use std::io::Read;
        let stderr = importing.0.as_mut().unwrap().stderr.as_mut().unwrap();
        // One at a time, so that nothing of the next line is taken.
        let (mut said, mut byte) = (Vec::new(), [0]);
        loop {
            stderr.read_exact(&mut byte).unwrap();
            match byte[0] {
                b'\n' => return String::from_utf8(said).unwrap(),
                byte => said.push(byte),
            }
        }
    };
    assert_eq!(line(&mut importing), "paused");
    assert!(!site.root().join("registry.db").exists());
    importing.interrupt();
    // It is said once the import is cancelled, on another thread.
    assert!(line(&mut importing).starts_with("cancelling"));
    std::fs::write(&go, "").unwrap();
    importing.end().exits(130);
    let status = site.run("status --json").exits(0).json();
    let runs = status[0]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (&runs[0]["status"], &runs[0]["error"]),
        (&json!("failed"), &json!("cancelled"))
    );
}

#[test]
fn status_lists_runs_and_published_release_per_collection() {
    let site = Site::new();
    site.run("check").exits(0);
    site.run("status").exits(0).says("nothing was imported yet");
    site.publish("r1");
    site.good("r2");
    site.run("import --collection demo --release r2").exits(0);
    let artifact = site.artifact("areas", "geojson", &square("other"));
    site.write_document("other", "r1", |document| {
        document["sources"][0]["artifacts"] = json!([artifact]);
        document["options"]["authority"] = json!("elsewhere");
        document["authorities"] = json!([{"key": "elsewhere", "name": "Elsewhere"}]);
    });
    site.run("import --collection other --release r1").exits(0);

    let status = site.run("status --json").exits(0).json();
    let short = |collection: &Value| {
        let runs = collection["runs"].as_array().unwrap().iter();
        let releases: Vec<_> = runs.map(|run| run["release_key"].clone()).collect();
        (
            collection["published_release"]["release_key"].clone(),
            releases,
        )
    };
    assert_eq!(status[0]["collection_key"], "demo");
    assert_eq!(
        short(&status[0]),
        (json!("r1"), vec![json!("r2"), json!("r1")])
    );
    assert_eq!(status[1]["collection_key"], "other");
    assert_eq!(short(&status[1]), (json!(null), vec![json!("r1")]));

    let text = site.run("status").exits(0);
    text.says("demo: publishes r1 (")
        .says("other: publishes nothing")
        .says(&format!(
            "completed: 1 areas, 1 boundaries, release id {}",
            site.release("r2").id
        ));
    let one = site.run("status --collection other").exits(0);
    assert!(!one.out.contains("demo"));
    site.run("status --collection nobody")
        .exits(1)
        .complains("collection nobody has no imports");
}

#[test]
fn status_of_an_abandoned_run_says_abandoned_and_how_to_retry() {
    let site = Site::new();
    let _server = stalled(&site);
    Importing::downloading(&site).kill();
    let id = site.run_id();
    site.wait_until_free(&id);
    site.run(&format!("status --run {id}"))
        .exits(0)
        .says("abandoned while downloading")
        .says(&format!("geogenius retry --run {id}"));
}

#[test]
fn status_run_shows_progress_for_a_live_run() {
    let site = Site::new();
    let _server = stalled(&site);
    let importing = Importing::downloading(&site);
    let id = site.run_id();
    let run = site
        .run(&format!("status --run {id} --json"))
        .exits(0)
        .json();
    assert_eq!(run["abandoned"], false);
    assert_eq!(run["progress"]["phase"], "downloading");
    let text = site.run(&format!("status --run {id}")).exits(0);
    let text = text.says("downloading");
    assert!(!text.out.contains("retry"));
    importing.kill();
}

#[test]
fn status_on_a_missing_root_exits_1_and_creates_nothing() {
    let site = Site::new();
    site.run("status")
        .exits(1)
        .complains("there is no catalog in");
    assert!(!site.root().exists());
}

#[test]
fn unknown_manifest_names_the_directories_searched() {
    let site = Site::new();
    site.run("import --collection demo --release none")
        .exits(1)
        .complains(site.manifests().to_str().unwrap());
}

#[test]
fn import_without_manifest_directories_is_a_usage_error() {
    let site = Site::new();
    let mut command = support::bare();
    command
        .arg("--root")
        .arg(site.root())
        .args(IMPORT.split(' '));
    Ran::of(command.output().unwrap())
        .exits(2)
        .complains("GEOGENIUS_MANIFESTS");
    assert!(!site.root().exists());
}

#[test]
fn settings_that_make_no_sense_are_usage_errors() {
    let site = Site::new();
    site.good("r1");
    site.run(&format!("{IMPORT} --threads 0"))
        .exits(2)
        .complains("threads must be positive");
    site.run(&format!("{IMPORT} --shapefile-mode magic"))
        .exits(2);
}

#[test]
fn missing_operator_file_says_how_to_add_it() {
    let site = Site::new();
    let artifact = json!({
        "logical_name": "areas", "format": "geojson", "operator_supplied": true,
        "sha256": "a".repeat(64), "bytes": 100,
    });
    site.write_manifest("r1", artifact);
    site.run(IMPORT).exits(1).complains("geogenius cache add");
}

#[test]
fn progress_goes_to_stderr_not_stdout() {
    let site = Site::new();
    site.good("r1");
    let ran = site.run(IMPORT).exits(0);
    for phase in ["downloading", "normalizing", "verifying"] {
        assert!(ran.err.lines().any(|line| line == phase), "{}", ran.err);
        assert!(!ran.out.contains(phase), "{}", ran.out);
    }
}

#[test]
fn the_publish_command_that_is_suggested_names_the_catalog_and_changes_nothing() {
    let site = Site::new();
    site.good("r1");
    let ran = site.run("import --collection demo --release r1").exits(0);
    let hint = ran.out.lines().last().unwrap();
    assert!(hint.contains("geogenius --root "), "{hint}");
    assert!(hint.contains(site.root().to_str().unwrap()), "{hint}");
    assert!(!hint.contains("--yes"), "{hint}");
}

#[test]
fn manifest_directories_before_and_after_the_command_are_all_searched_in_order() {
    let site = Site::new();
    site.good("r1");
    let empty = site.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let mut command = site.command("import --collection demo --release r1 --manifests");
    Ran::of(command.arg(&empty).output().unwrap()).exits(0);
    let mut command = site.command("import --collection demo --release r9 --manifests");
    let ran = Ran::of(command.arg(&empty).output().unwrap()).exits(1);
    let searched = format!("[{}, {}]", site.manifests().display(), empty.display());
    ran.complains(&searched);
}

#[test]
fn only_the_last_attempt_at_a_release_is_offered_for_a_retry() {
    let site = failed();
    let first = site.run_id();
    site.run(&format!("retry --run {first}")).exits(1);
    let second = site.run_id();
    let ran = site.run("status").exits(0);
    assert!(ran.out.contains(&format!("retry --run {second}")));
    assert!(!ran.out.contains(&format!("retry --run {first}")));
}

/// Killing a writer leaves a journal that only a writer can roll back.
#[cfg(unix)]
#[test]
fn retry_works_after_an_interrupted_write_to_the_registry() {
    let site = failed();
    let id = site.run_id();
    correct(&site);
    // A transaction that has begun to write to the file, as a crash would leave it.
    let files = ["registry.db", "registry.db-journal"].map(|name| site.root().join(name));
    let mut writer = library::registry::connect(&site.root());
    writer
        .batch_execute(
            "PRAGMA cache_size = 5; BEGIN IMMEDIATE; CREATE TABLE junk (v);
             WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 500)
             INSERT INTO junk SELECT randomblob(1000) FROM n",
        )
        .unwrap();
    let left = files.each_ref().map(|file| std::fs::read(file).unwrap());
    drop(writer);
    for (file, bytes) in files.iter().zip(left) {
        std::fs::write(file, bytes).unwrap();
    }
    site.run("status").exits(1).complains("geogenius check");
    site.run(&format!("retry --run {id}")).exits(0);
}

#[test]
fn a_failed_import_is_never_reported_as_published() {
    let site = failed();
    let id = site.run_id();
    let ran = site.run(&format!("retry --run {id} --publish --json"));
    let report = ran.exits(1).json();
    assert_eq!(
        (&report["status"], &report["published"]),
        (&json!("failed"), &json!(false))
    );
}

#[test]
fn artifacts_are_those_of_the_latest_attempt() {
    let site = failed();
    let first = site.run_id();
    let artifact = site.artifact("areas", "geojson", b"still not JSON");
    let corrected = artifact["sha256"].clone();
    site.write_document("demo", "r1", |document| {
        document["sources"][0]["artifacts"] = json!([artifact]);
        document["sources"][0]["release_key"] = json!("corrected");
    });
    site.run(&format!("retry --run {first}")).exits(1);
    let artifacts = site.run("artifacts --collection demo --release r1 --json");
    assert_eq!(artifacts.exits(0).json()[0]["expected_sha256"], corrected);
}

#[test]
fn status_says_how_much_of_a_phase_is_done() {
    let site = Site::new();
    let catalog = Catalog::open(site.root()).unwrap();
    let small = library::fixture::small();
    let guard = catalog
        .begin_run(&library::fixture::candidate("demo", "r1", &small))
        .unwrap();
    let progress = json!({"done": 3, "total": 7});
    catalog.set_progress(&guard, &progress).unwrap();
    site.run("status").exits(0).says("pending: 3 of 7");
}

#[test]
fn the_first_directory_that_has_the_manifest_wins() {
    let site = Site::new();
    site.good("r1");
    let second = site.dir.path().join("second").join("demo");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("r1.json"), "not a manifest").unwrap();
    let mut command = site.command("import --collection demo --release r1 --manifests");
    Ran::of(command.arg(second.parent().unwrap()).output().unwrap()).exits(0);
}
