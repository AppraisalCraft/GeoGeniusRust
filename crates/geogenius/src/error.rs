//! Library errors.

use crate::catalog::CandidateError;
use crate::ids::{ReleaseId, RunId};
use crate::uri::UriError;
use std::path::PathBuf;

/// Convenient result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// A GeoGenius failure.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    InvalidArgument(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Constraint(String),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error("verification failed: {}", .0.join("; "))]
    Verification(Vec<String>),
    #[error(transparent)]
    Candidate(#[from] CandidateError),
    #[error("{count} area keys belong to another collection (first: {area_key}, owned by {owner})")]
    AreaKeyConflict {
        area_key: String,
        owner: String,
        count: u64,
    },
    /// `path` is the file, when there is one.
    #[error("manifest{}: {reason}", .path.as_ref().map(|p| format!(" {}", p.display())).unwrap_or_default())]
    Manifest {
        path: Option<PathBuf>,
        reason: String,
    },
    #[error("artifact {logical_name}: {reason}")]
    Artifact {
        logical_name: String,
        reason: String,
    },
    #[error("could not download {url}: {reason}")]
    Download { url: String, reason: String },
    #[error("the catalog was opened read-only")]
    ReadOnly,
    #[error("the outcome of import run {run_id} is unknown: {cause}")]
    OutcomeUnknown { run_id: RunId, cause: String },
    #[error(
        "an interrupted write must be rolled back first: open the catalog normally once, then try again"
    )]
    RecoveryRequired,
    #[error("release {release_id} is retired")]
    ReleaseRetired { release_id: ReleaseId },
    #[error("unsupported format version {found} (supported {supported})")]
    UnsupportedFormat { found: i32, supported: i32 },
    #[error("{} is not a GeoGenius file", path.display())]
    NotAGeoGeniusFile { path: PathBuf },
    #[error("SQLite is missing {0}")]
    MissingSqliteFeature(&'static str),
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] diesel::result::Error),
    #[error(transparent)]
    Connection(#[from] diesel::ConnectionError),
}

impl From<UriError> for Error {
    fn from(error: UriError) -> Self {
        Error::InvalidArgument(match error {
            UriError::NotAbsolute => "path must be absolute".to_string(),
            UriError::Unc => "UNC paths are not supported".to_string(),
        })
    }
}

/// Why a geometry was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GeometryError {
    #[error("geometry must be POLYGON or MULTIPOLYGON, got {0}")]
    NotPolygonal(String),
    #[error("geometry must not be empty")]
    Empty,
    #[error(
        "geometry coordinates are out of range for SRID 4326 (x {min_x}..{max_x}, y {min_y}..{max_y})"
    )]
    OutOfRange {
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
    },
    #[error("geometry could not be repaired into a valid nonempty polygon")]
    Unrepairable,
    #[error("{0}")]
    Wkb(String),
}
