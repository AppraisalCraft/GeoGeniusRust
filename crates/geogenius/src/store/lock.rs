//! OS file locks for import attempts.

use crate::error::Result;
use std::path::Path;

#[cfg(not(target_arch = "wasm32"))]
use std::fs::{File, OpenOptions};

/// Holds a shared lock until dropped. The lock file is left in place.
#[derive(Debug)]
pub struct ShareGuard {
    #[cfg(not(target_arch = "wasm32"))]
    _file: File,
}

/// Holds an exclusive lock until dropped. The lock file is left in place.
#[derive(Debug)]
pub struct ExclusiveGuard {
    #[cfg(not(target_arch = "wasm32"))]
    _file: File,
}

#[cfg(target_arch = "wasm32")]
pub fn lock_shared(_path: &Path) -> Result<ShareGuard> {
    Ok(ShareGuard {})
}

#[cfg(target_arch = "wasm32")]
pub fn lock_shared_existing(_path: &Path) -> Result<Option<ShareGuard>> {
    Ok(None)
}

#[cfg(target_arch = "wasm32")]
pub fn try_lock_exclusive(_path: &Path) -> Result<Option<ExclusiveGuard>> {
    Ok(Some(ExclusiveGuard {}))
}

#[cfg(target_arch = "wasm32")]
pub fn is_live(_path: &Path) -> Result<bool> {
    Ok(false)
}

#[cfg(target_arch = "wasm32")]
pub fn is_free(_path: &Path) -> Result<bool> {
    Ok(true)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn lock_shared(path: &Path) -> Result<ShareGuard> {
    let file = open_create(path)?;
    file.lock_shared()?;
    Ok(ShareGuard { _file: file })
}

/// Like `lock_shared`, but creates nothing. `None` when there is no lock file.
#[cfg(not(target_arch = "wasm32"))]
pub fn lock_shared_existing(path: &Path) -> Result<Option<ShareGuard>> {
    if !path.exists() {
        return Ok(None);
    }
    let file = OpenOptions::new().read(true).open(path)?;
    file.lock_shared()?;
    Ok(Some(ShareGuard { _file: file }))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn try_lock_exclusive(path: &Path) -> Result<Option<ExclusiveGuard>> {
    let file = open_create(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(ExclusiveGuard { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_live(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let file = OpenOptions::new().read(true).open(path)?;
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_free(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(true);
    }
    let file = OpenOptions::new().read(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            Ok(true)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_create(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}
