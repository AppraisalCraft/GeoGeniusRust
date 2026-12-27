//! Imports that are stopped or broken at the points named in `geogenius::test_hooks`. Hooks
//! belong to a thread, so an observer sets them on the import's own when it hears `Started`.

mod importing;
mod support;

use geogenius::Error;
use geogenius::catalog::{RunInfo, RunStatus};
use geogenius::import::{
    CancellationToken, ImportError, ImportEvent, ImportRequest, Importer, Observer, Unrecorded,
};
use geogenius::test_hooks::{on, set_fail_point};
use importing::*;
use serde_json::json;
use support::registry;

/// No run can be changed any more.
const DENY: &str = "CREATE TRIGGER deny BEFORE UPDATE ON import_run
    BEGIN SELECT RAISE(ABORT, 'denied'); END";

/// Calls `arm` on the import's thread before its first phase.
fn when_started(site: &Site, arm: impl Fn() + Send + Sync + 'static) -> Observer {
    site.observer(move |event| {
        if let ImportEvent::Started { .. } = event {
            arm();
        }
    })
}

fn importer(site: &Site, observer: Observer) -> Importer {
    site.builder().observer(observer).build().unwrap()
}

fn go(importer: &Importer, request: ImportRequest) -> Result<RunInfo, ImportError> {
    importer.import_blocking(request, &CancellationToken::new())
}

/// A site that serves "r1".
fn serving() -> Site {
    let site = Site::new();
    site.import(published(site.rows("r1", &[dot("1")])))
        .unwrap();
    site
}

fn served(site: &Site) -> String {
    let published = site.catalog().published_release("demo").unwrap();
    published.unwrap().release_key
}

#[test]
fn cancel_during_each_phase() {
    let site = serving();
    for (n, phase) in [
        "downloading",
        "validating",
        "staging",
        "normalizing",
        "relating",
        "indexing",
        "verifying",
        "publishing",
    ]
    .iter()
    .enumerate()
    {
        let cancel = CancellationToken::new();
        let point = format!("import.{phase}.begin");
        let observer = when_started(&site, {
            let cancel = cancel.clone();
            move || {
                let cancel = cancel.clone();
                on(&point, Box::new(move || cancel.cancel()));
            }
        });
        let request = published(site.rows(&format!("c{n}"), &small_world()));
        let result = importer(&site, observer).import_blocking(request.clone(), &cancel);
        let run = failure(result);
        assert_eq!(run.error.as_deref(), Some("cancelled"), "{phase}");
        assert_eq!(run.progress["phase"], json!(phase));
        assert!(site.is_let_go(&run.id), "{phase}");
        assert_eq!(served(&site), "r1", "{phase}");
        let again = site.builder().build().unwrap();
        let request = ImportRequest {
            publish: false,
            ..request
        };
        let run = again.retry_blocking(&run.id, request, &CancellationToken::new());
        assert_eq!(run.unwrap().status, RunStatus::Completed, "{phase}");
    }
}

/// The last moment before the commit, which is after the file was read once more.
#[test]
fn cancel_while_the_finished_file_is_checked_again() {
    let site = serving();
    for (release, publish) in [("r2", false), ("r3", true)] {
        let cancel = CancellationToken::new();
        let observer = when_started(&site, {
            let cancel = cancel.clone();
            move || {
                let cancel = cancel.clone();
                on("finish.before_txn", Box::new(move || cancel.cancel()));
            }
        });
        let request = ImportRequest {
            publish,
            ..site.rows(release, &[dot("1")])
        };
        let run = failure(importer(&site, observer).import_blocking(request, &cancel));
        assert_eq!(run.error.as_deref(), Some("cancelled"), "{release}");
        assert_eq!(served(&site), "r1", "{release}");
    }
}

#[test]
fn failure_inside_publishing_leaves_the_run_not_completed() {
    let site = serving();
    let data = site.layout.clone();
    let observer = site.observer(move |event| {
        if let ImportEvent::Started { run_id, .. } = event {
            let path = data.data_path(run_id);
            let damage = move || std::fs::write(&path, b"not a database").unwrap();
            on("import.publishing.begin", Box::new(damage));
        }
    });
    let request = published(site.rows("r2", &[dot("2")]));
    let run = failure(go(&importer(&site, observer), request));
    assert_eq!(run.progress["phase"], "publishing");
    let release = site.catalog().release("demo", "r2").unwrap().unwrap();
    assert!(release.completed_at.is_none());
    assert_eq!(served(&site), "r1");
}

#[test]
fn unrecorded_outcome_keeps_the_original_error() {
    let site = Site::new();
    let root = site.root().to_path_buf();
    let observer = when_started(&site, move || {
        let root = root.clone();
        let deny = move || registry::execute(&root, DENY);
        on("import.fail.before_record", Box::new(deny));
    });
    let request = site.rows("r1", &[json!({"stage_fail": "torn"})]);
    let result = go(&importer(&site, observer), request);
    let expected = r#"provider "script" could not stage artifact world: torn"#;
    let Err(ImportError::Unrecorded {
        run_id: Some(run_id),
        state: Unrecorded::OutcomeUnknown,
        cause,
    }) = result
    else {
        panic!("{result:?}")
    };
    assert_eq!(cause, expected);
    // Those who listen hear of it all the same, and the run can be tried again.
    assert_eq!(site.told().last().unwrap(), &format!("failed: {expected}"));
    assert!(site.is_let_go(&run_id));
    registry::execute(site.root(), "DROP TRIGGER deny");
    assert!(site.run(&run_id).abandoned);
    let again = site.builder().build().unwrap();
    let request = site.rows("r1", &[dot("1")]);
    again
        .retry_blocking(&run_id, request, &CancellationToken::new())
        .unwrap();
}

#[test]
fn a_run_that_cannot_enter_its_first_phase_is_not_started() {
    let site = Site::new();
    let root = site.root().to_path_buf();
    let observer = when_started(&site, move || registry::execute(&root, DENY));
    let result = go(&importer(&site, observer), site.rows("r1", &[dot("1")]));
    assert!(matches!(
        result,
        Err(ImportError::Unrecorded {
            run_id: Some(_),
            state: Unrecorded::NotStarted,
            ..
        })
    ));
}

/// Whatever goes wrong once the run is completed, it is a success.
#[test]
fn trouble_after_the_finishing_commit_is_not_a_failure() {
    let site = Site::new();
    let observer = when_started(&site, || {
        on("finish.after_commit", Box::new(|| panic!("too late")));
    });
    let request = published(site.rows("r1", &[dot("1")]));
    let run = go(&importer(&site, observer), request).unwrap();
    assert_eq!((run.status, run.error), (RunStatus::Completed, None));
    assert_eq!(site.told()[8..], ["publishing", "published", "completed"]);
    assert_eq!(served(&site), "r1");
}

#[test]
fn thread_spawn_failure_registers_nothing() {
    let site = Site::new();
    let importer = site.builder().build().unwrap();
    set_fail_point("import.thread.spawn");
    let result = go(&importer, site.rows("r1", &[dot("1")]));
    assert!(matches!(result, Err(ImportError::Setup(Error::Io(_)))));
    assert!(site.catalog().runs(None).unwrap().is_empty());
    assert!(site.catalog().releases("demo").unwrap().is_empty());
    go(&importer, site.rows("r1", &[dot("1")])).unwrap();
}
