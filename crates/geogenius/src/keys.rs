//! Identifier and file-name rules.

use crate::error::{Error, Result};

pub fn compose_area_key(authority: &str, area_type: &str, code: &str) -> String {
    format!("{authority}:{area_type}:{code}")
}

pub fn validate_key(value: &str, field: &'static str) -> Result<()> {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err(Error::InvalidArgument(format!(
            "{field} is not a valid key"
        )));
    };
    let first_ok = first.is_ascii_lowercase() || first == '_';
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if first_ok && rest_ok {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "{field} {value} is not a valid key"
        )))
    }
}

pub fn validate_file_name(value: &str, field: &'static str) -> Result<()> {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err(Error::InvalidArgument(format!(
            "{field} is not a valid file name"
        )));
    };
    let first_ok = first.is_ascii_lowercase() || first.is_ascii_digit();
    let rest_ok =
        chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'));
    if first_ok && rest_ok {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "{field} {value} is not a valid file name"
        )))
    }
}

pub fn is_windows_device_name(value: &str) -> bool {
    let stem = value.split('.').next().unwrap_or(value);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || com_or_lpt(&upper)
}

fn com_or_lpt(upper: &str) -> bool {
    let digits = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"));
    matches!(digits, Some(d) if d.len() == 1 && matches!(d.as_bytes()[0], b'1'..=b'9'))
}

pub fn require_non_blank(value: &str, field: &'static str) -> Result<()> {
    if value.trim().is_empty() {
        Err(Error::InvalidArgument(format!("{field} must not be blank")))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_and_validate() {
        assert_eq!(
            compose_area_key("census", "county", "06075"),
            "census:county:06075"
        );
        assert!(validate_key("Census", "authority").is_err());
        assert!(validate_file_name("2025-09", "release").is_ok());
        assert!(validate_file_name("../x", "release").is_err());
        assert!(require_non_blank("  ", "name").is_err());
    }
}
