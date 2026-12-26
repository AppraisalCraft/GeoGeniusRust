//! Imports from async code.

use super::{ImportError, ImportRequest, Importer, Progress, lost};
use crate::artifact::CancellationToken;
use crate::catalog::RunInfo;
use crate::error::Error;
use crate::ids::RunId;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::oneshot;

type Outcome = Result<RunInfo, ImportError>;

impl Importer {
    /// Start an import. Resolves as soon as its run is registered, or refused. Dropping the
    /// future before that cancels the import.
    pub async fn start(&self, request: ImportRequest) -> Result<ImportHandle, ImportError> {
        self.begin(request, None).await
    }

    /// Like `start`, for another attempt at a release whose latest run failed or was abandoned.
    pub async fn retry(
        &self,
        failed_run_id: &RunId,
        request: ImportRequest,
    ) -> Result<ImportHandle, ImportError> {
        self.begin(request, Some(*failed_run_id)).await
    }

    async fn begin(
        &self,
        request: ImportRequest,
        retry: Option<RunId>,
    ) -> Result<ImportHandle, ImportError> {
        let cancel = CancellationToken::new();
        let unless_started = cancel.clone().drop_guard();
        let (tell_started, started) = oneshot::channel();
        let (tell_ended, ended) = oneshot::channel();
        self.spawn(
            request,
            retry,
            cancel.clone(),
            move |run, progress| {
                let _ = tell_started.send((run.clone(), progress.clone()));
            },
            move |outcome| {
                let _ = tell_ended.send(outcome);
            },
        )?;
        let Ok((run, progress)) = started.await else {
            return Err(match ended.await {
                Ok(Err(error)) => error,
                _ => lost(),
            });
        };
        unless_started.disarm();
        Ok(ImportHandle {
            run,
            progress,
            cancel,
            ended,
            outcome: None,
            detached: false,
        })
    }
}

/// An import that is running. Dropping the handle cancels it, unless `detach` was called. What
/// is already completed stays completed.
#[must_use = "dropping the handle cancels the import; `detach` lets it run on"]
pub struct ImportHandle {
    run: RunInfo,
    progress: Arc<Mutex<Progress>>,
    cancel: CancellationToken,
    ended: oneshot::Receiver<Outcome>,
    outcome: Option<Outcome>,
    detached: bool,
}

impl ImportHandle {
    /// The run as it was registered.
    pub fn run(&self) -> &RunInfo {
        &self.run
    }

    /// The latest counters.
    pub fn progress(&self) -> Progress {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the import to stop. It then fails with the error "cancelled".
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Wait for the end. Dropping this future does not stop the import, and once it has given
    /// the outcome it gives the same one again.
    pub async fn wait(&mut self) -> Result<RunInfo, ImportError> {
        if self.outcome.is_none() {
            let outcome = (&mut self.ended).await;
            self.outcome = Some(outcome.unwrap_or_else(|_| Err(lost())));
        }
        self.outcome.as_ref().map_or_else(|| Err(lost()), repeated)
    }

    /// Let the import run on by itself. `Catalog::await_run` can still wait for it.
    pub fn detach(mut self) {
        self.detached = true;
    }
}

impl Drop for ImportHandle {
    fn drop(&mut self) {
        if !self.detached {
            self.cancel.cancel();
        }
    }
}

/// An outcome cannot be cloned only because `Error` cannot, and a started import has none.
fn repeated(outcome: &Outcome) -> Outcome {
    match outcome {
        Ok(run) => Ok(run.clone()),
        Err(ImportError::Refused(refusal)) => Err(ImportError::Refused(refusal.clone())),
        Err(ImportError::Failed(run)) => Err(ImportError::Failed(run.clone())),
        Err(ImportError::Unrecorded {
            run_id,
            state,
            cause,
        }) => Err(ImportError::Unrecorded {
            run_id: *run_id,
            state: *state,
            cause: cause.clone(),
        }),
        Err(ImportError::Setup(error)) => {
            Err(ImportError::Setup(Error::Constraint(error.to_string())))
        }
    }
}
