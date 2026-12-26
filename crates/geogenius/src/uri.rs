//! SQLite file URIs.

use std::path::Path;

/// Why a path cannot be turned into a SQLite file URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UriError {
    /// The path is not absolute.
    NotAbsolute,
    /// The path is a UNC, verbatim UNC, or device-namespace path.
    Unc,
}

/// Build a SQLite `file:` URI for an absolute local path.
///
/// `query` is appended after `?` when it is not empty. Only ASCII letters,
/// digits, `-._~/` and the Windows drive colon are left unencoded.
pub fn file_uri(path: &Path, query: &str) -> Result<String, UriError> {
    let encoded = encode_path(path)?;
    if query.is_empty() {
        Ok(format!("file:{encoded}"))
    } else {
        Ok(format!("file:{encoded}?{query}"))
    }
}

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
}

fn percent_encode(bytes: &[u8], keep_colon: bool) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if unreserved(byte) || (keep_colon && byte == b':') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex(byte >> 4));
            out.push(hex(byte & 0x0f));
        }
    }
    out
}

fn hex(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + (nibble - 10)) as char,
    }
}

#[cfg(unix)]
fn encode_path(path: &Path) -> Result<String, UriError> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute() {
        return Err(UriError::NotAbsolute);
    }
    Ok(percent_encode(path.as_os_str().as_bytes(), false))
}

#[cfg(windows)]
fn encode_path(path: &Path) -> Result<String, UriError> {
    let text = path_to_string(path)?;
    let normalized = normalize_windows_path(&text)?;
    Ok(percent_encode(normalized.as_bytes(), true))
}

#[cfg(windows)]
fn path_to_string(path: &Path) -> Result<String, UriError> {
    // Refuse a lossy conversion: an unpaired surrogate is not a path this encoder accepts.
    match path.to_str() {
        Some(text) => Ok(text.to_string()),
        None => Err(UriError::NotAbsolute),
    }
}

#[cfg(windows)]
fn normalize_windows_path(text: &str) -> Result<String, UriError> {
    let slashed = text.replace('\\', "/");
    if slashed.starts_with("//./")
        || slashed.starts_with("//?/") && is_device_or_unc_verbatim(&slashed)
    {
        return Err(UriError::Unc);
    }
    if slashed.starts_with("//") && !slashed.starts_with("//?/") {
        return Err(UriError::Unc);
    }

    let disk = if let Some(rest) = slashed.strip_prefix("//?/") {
        rest
    } else {
        slashed.as_str()
    };

    if disk.starts_with("//") || disk.starts_with("UNC/") || disk.starts_with("unc/") {
        return Err(UriError::Unc);
    }

    let bytes = disk.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !drive {
        return Err(UriError::NotAbsolute);
    }
    if bytes.len() == 2 || bytes[2] != b'/' {
        return Err(UriError::NotAbsolute);
    }
    Ok(format!("/{disk}"))
}

#[cfg(windows)]
fn is_device_or_unc_verbatim(slashed: &str) -> bool {
    let rest = slashed.strip_prefix("//?/").unwrap_or("");
    let upper = rest.to_ascii_uppercase();
    upper.starts_with("UNC/") || !(rest.len() >= 2 && rest.as_bytes()[1] == b':')
}

#[cfg(not(any(unix, windows)))]
fn encode_path(path: &Path) -> Result<String, UriError> {
    let text = path.to_str().ok_or(UriError::NotAbsolute)?;
    if !text.starts_with('/') {
        return Err(UriError::NotAbsolute);
    }
    Ok(percent_encode(text.as_bytes(), false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn plain_path() {
        assert_eq!(
            file_uri(Path::new("/tmp/a.ggr"), "").unwrap(),
            "file:/tmp/a.ggr"
        );
    }

    #[cfg(unix)]
    #[test]
    fn query_is_appended() {
        assert_eq!(
            file_uri(Path::new("/tmp/a.ggr"), "mode=ro&immutable=1").unwrap(),
            "file:/tmp/a.ggr?mode=ro&immutable=1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn reserved_and_non_ascii_bytes_are_encoded() {
        assert_eq!(
            file_uri(Path::new("/t/r é l/50%?#.ggr"), "").unwrap(),
            "file:/t/r%20%C3%A9%20l/50%25%3F%23.ggr"
        );
    }

    #[cfg(unix)]
    #[test]
    fn literal_backslash_is_encoded() {
        assert_eq!(
            file_uri(Path::new("/tmp/a\\b"), "").unwrap(),
            "file:/tmp/a%5Cb"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_path() {
        assert_eq!(
            file_uri(Path::new(r"C:\data\a b.ggr"), "").unwrap(),
            "file:/C:/data/a%20b.ggr"
        );
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_drive_path() {
        assert_eq!(
            file_uri(Path::new(r"\\?\C:\data\a.ggr"), "").unwrap(),
            "file:/C:/data/a.ggr"
        );
    }

    #[cfg(windows)]
    #[test]
    fn unc_path_is_refused() {
        assert_eq!(
            file_uri(Path::new(r"\\server\share\a.ggr"), ""),
            Err(UriError::Unc)
        );
        assert_eq!(
            file_uri(Path::new(r"\\?\UNC\server\share\a.ggr"), ""),
            Err(UriError::Unc)
        );
    }

    #[test]
    fn relative_path_is_refused() {
        assert_eq!(
            file_uri(Path::new("relative/a.ggr"), ""),
            Err(UriError::NotAbsolute)
        );
    }
}
