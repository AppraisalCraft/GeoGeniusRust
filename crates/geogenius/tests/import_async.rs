mod importing;
mod support;

use geogenius::catalog::{CandidateError, RunStatus};
use geogenius::import::{ImportError, ImportEvent, ImportOptions, Observer, Progress};
use importing::*;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Fails the test when an import that should go on does not.
async fn soon<T>(future: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, future).await.expect("in time")
}

/// The import stands still until the runtime has done other work, while someone waits for the
/// import. If it kept the runtime from that work, neither would ever end.
async fn runs_beside_other_work() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Normalizing);
    let importer = site.builder().observer(observer).build().unwrap();
    let request = published(site.rows("r1", &small_world()));
    let mut handle = soon(importer.start(request)).await.unwrap();
    let other_work = async {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        pause.go();
    };
    let (outcome, ()) = soon(async { tokio::join!(handle.wait(), other_work) }).await;
    assert_eq!(outcome.unwrap().status, RunStatus::Completed);
}

#[tokio::test(flavor = "current_thread")]
async fn runs_on_a_current_thread_runtime_without_blocking_it() {
    runs_beside_other_work().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_on_a_multi_thread_runtime() {
    runs_beside_other_work().await;
}

#[tokio::test]
async fn start_resolves_after_registration_with_the_run() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Downloading);
    let importer = site.builder().observer(observer).build().unwrap();
    let mut handle = soon(importer.start(site.rows("r1", &[dot("1")])))
        .await
        .unwrap();
    assert_eq!(handle.run().status, RunStatus::Pending);
    assert_eq!(handle.run().attempt, 1);
    assert_eq!(site.told()[0], "started 1");
    assert!(site.catalog().run(&handle.run().id).unwrap().is_some());
    pause.go();
    let run = soon(handle.wait()).await.unwrap();
    assert_eq!(run.id, handle.run().id);
}

#[tokio::test]
async fn start_returns_refusals_without_leaving_work_behind() {
    let site = Site::new();
    let importer = site.builder().build().unwrap();
    let request = site.rows("r1", &[dot("1")]);
    let mut handle = importer.start(request.clone()).await.unwrap();
    soon(handle.wait()).await.unwrap();
    let told = site.told().len();
    let refused = soon(importer.start(request)).await;
    assert!(matches!(
        refused,
        Err(ImportError::Refused(CandidateError::Protected))
    ));
    assert_eq!(site.told().len(), told);
    assert_eq!(site.catalog().runs(None).unwrap().len(), 1);
    let staging = site.layout.staging_path(&handle.run().id);
    let work = staging.parent().unwrap().parent().unwrap();
    assert_eq!(std::fs::read_dir(work).unwrap().count(), 0);
}

#[tokio::test]
async fn dropping_start_future_cancels_and_records_failed() {
    let site = Site::new();
    let importer = site.builder().build().unwrap();
    let request = site.rows("r1", &[dot("1")]);
    let (go, hold) = channel();
    *site.script.hold.lock().unwrap() = Some(hold);
    let start = importer.start(request.clone());
    let given_up = tokio::time::timeout(Duration::from_millis(50), start).await;
    assert!(given_up.is_err());
    go.send(()).unwrap();
    soon(async {
        while site.told().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!(site.told(), ["started 1", "failed: cancelled"]);
    let run = site.catalog().runs(None).unwrap().remove(0);
    assert_eq!(run.error.as_deref(), Some("cancelled"));
    assert!(site.is_let_go(&run.id));
    let mut handle = importer.retry(&run.id, request).await.unwrap();
    assert_eq!(soon(handle.wait()).await.unwrap().attempt, 2);
}

#[tokio::test]
async fn dropping_the_handle_cancels() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Normalizing);
    let importer = site.builder().observer(observer).build().unwrap();
    let handle = importer.start(site.rows("r1", &[dot("1")])).await.unwrap();
    let id = handle.run().id;
    pause.wait();
    drop(handle);
    pause.go();
    site.wait_until_let_go(&id);
    assert_eq!(site.run(&id).error.as_deref(), Some("cancelled"));
}

#[tokio::test]
async fn detached_import_completes() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Normalizing);
    let importer = site.builder().observer(observer).build().unwrap();
    let handle = importer.start(site.rows("r1", &[dot("1")])).await.unwrap();
    let id = handle.run().id;
    pause.wait();
    handle.detach();
    pause.go();
    site.wait_until_let_go(&id);
    assert_eq!(site.run(&id).status, RunStatus::Completed);
}

#[tokio::test]
async fn dropping_the_handle_after_completion_changes_nothing() {
    let site = Site::new();
    let importer = site.builder().build().unwrap();
    let request = published(site.rows("r1", &[dot("1")]));
    let mut handle = importer.start(request).await.unwrap();
    let run = soon(handle.wait()).await.unwrap();
    drop(handle);
    assert_eq!(site.run(&run.id).status, RunStatus::Completed);
    let published = site.catalog().published_release("demo").unwrap().unwrap();
    assert_eq!(published.id, run.release_id);
}

#[tokio::test]
async fn wait_can_be_cancelled_and_called_again() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Staging);
    let importer = site.builder().observer(observer).build().unwrap();
    let mut handle = importer.start(site.rows("r1", &[dot("1")])).await.unwrap();
    let given_up = tokio::time::timeout(Duration::from_millis(20), handle.wait()).await;
    assert!(given_up.is_err());
    pause.go();
    let run = soon(handle.wait()).await.unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(handle.wait().await.unwrap(), run);
}

#[tokio::test]
async fn cancel_then_wait_reports_failed_cancelled() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Staging);
    let importer = site.builder().observer(observer).build().unwrap();
    let request = published(site.rows("r1", &[dot("1")]));
    let mut handle = importer.start(request.clone()).await.unwrap();
    pause.wait();
    handle.cancel();
    pause.go();
    for _ in 0..2 {
        let run = failure(soon(handle.wait()).await);
        assert_eq!(run.error.as_deref(), Some("cancelled"));
        assert!(site.is_let_go(&run.id));
    }
    assert_eq!(handle.progress().phase, RunStatus::Failed);
    assert!(site.catalog().published_release("demo").unwrap().is_none());
    let importer = site.builder().build().unwrap();
    let mut handle = importer.retry(&handle.run().id, request).await.unwrap();
    soon(handle.wait()).await.unwrap();
}

#[cfg(any(feature = "download", feature = "download-native-tls"))]
#[tokio::test]
async fn cancel_interrupts_a_download_backoff() {
    use std::io::{BufRead, BufReader, Write};
    let site = Site::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let (tell_asked, asked) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = BufReader::new(stream.try_clone().unwrap()).lines();
        request.map_while(Result::ok).find(String::is_empty);
        let busy = "HTTP/1.1 429 Busy\r\nRetry-After: 60\r\nContent-Length: 0\r\n\r\n";
        stream.write_all(busy.as_bytes()).unwrap();
        tell_asked.send(()).unwrap();
    });
    let artifact = serde_json::json!({
        "logical_name": "a", "format": "lines", "url": url, "sha256": "0".repeat(64), "bytes": 1,
    });
    let manifest = site.manifest("r1", vec![source("s", "script", vec![artifact])]);
    let importer = site.builder().build().unwrap();
    let mut handle = importer.start(request(manifest)).await.unwrap();
    soon(asked).await.unwrap();
    // Long enough for the answer to arrive and the wait to begin.
    tokio::time::sleep(Duration::from_millis(100)).await;
    handle.cancel();
    assert_eq!(reason(soon(handle.wait()).await), "cancelled");
}

#[tokio::test]
async fn progress_is_an_owned_copy_of_the_latest_counters() {
    let site = Site::new();
    let rows: Vec<_> = (0..60).map(|n| dot(&n.to_string())).collect();
    let options = ImportOptions {
        page_rows: 1,
        ..ImportOptions::default()
    };
    let (observer, pause) = site.paused_at(RunStatus::Relating);
    let importer = site.builder().options(options).observer(observer);
    let importer = importer.build().unwrap();
    let mut handle = importer.start(site.rows("r1", &rows)).await.unwrap();
    let mut seen: Vec<Progress> = Vec::new();
    while seen
        .last()
        .is_none_or(|last| last.phase != RunStatus::Relating)
    {
        seen.push(handle.progress());
        tokio::time::sleep(Duration::from_micros(200)).await;
    }
    for pair in seen.windows(2) {
        assert!(pair[0].phase != pair[1].phase || pair[0].done <= pair[1].done);
        assert_eq!(pair[0].run_id, handle.run().id);
    }
    let normalizing = |p: &&Progress| p.phase == RunStatus::Normalizing && p.done > 0;
    let counted = seen.iter().find(normalizing).unwrap();
    assert_eq!(counted.total, Some(60));
    pause.go();
    soon(handle.wait()).await.unwrap();
    assert_eq!(handle.progress().phase, RunStatus::Completed);
}

#[test]
fn runtime_shutdown_cancels_an_undetached_import() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Normalizing);
    let importer = site.builder().observer(observer).build().unwrap();
    let request = site.rows("r1", &[dot("1")]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let (tell, told) = channel();
    runtime.spawn(async move {
        let mut handle = importer.start(request).await.unwrap();
        tell.send(handle.run().id).unwrap();
        handle.wait().await
    });
    let id = told.recv_timeout(Duration::from_secs(20)).unwrap();
    pause.wait();
    runtime.shutdown_timeout(Duration::from_secs(20));
    pause.go();
    site.wait_until_let_go(&id);
    assert_eq!(site.run(&id).error.as_deref(), Some("cancelled"));
}

/// Neither ends before the other has begun to work.
#[tokio::test]
async fn two_imports_of_different_releases_run_at_once() {
    let site = Site::new();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let meet: Observer = Arc::new(move |event: &ImportEvent| {
        if matches!(event, ImportEvent::PhaseAdvanced { phase, .. } if *phase == RunStatus::Staging)
        {
            barrier.wait();
        }
    });
    let importer = site.builder().observer(meet).build().unwrap();
    let mut one = importer
        .start(site.rows("r1", &small_world()))
        .await
        .unwrap();
    let mut two = importer
        .start(site.rows("r2", &small_world()))
        .await
        .unwrap();
    let (one, two) = soon(async { tokio::join!(one.wait(), two.wait()) }).await;
    assert_ne!(one.unwrap().release_id, two.unwrap().release_id);
}

#[tokio::test]
async fn second_import_of_the_same_release_is_live_import() {
    let site = Site::new();
    let (observer, pause) = site.paused_at(RunStatus::Staging);
    let importer = site.builder().observer(observer).build().unwrap();
    let request = site.rows("r1", &[dot("1")]);
    let mut handle = importer.start(request.clone()).await.unwrap();
    pause.wait();
    let refused = soon(importer.start(request)).await.err();
    let Some(ImportError::Refused(CandidateError::LiveImport { run_id })) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(run_id, handle.run().id);
    pause.go();
    soon(handle.wait()).await.unwrap();
}

#[test]
fn the_handle_can_move_between_threads() {
    fn movable<T: Send>(_: &Mutex<Option<T>>) {}
    movable::<geogenius::import::ImportHandle>(&Mutex::new(None));
}
