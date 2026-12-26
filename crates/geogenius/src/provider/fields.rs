//! Reading payload values and manifest options.

use serde_json::{Map, Value};

/// The text of a value that is there: a string without the space around it, or a number.
/// Blank strings and everything else count as absent.
///
/// The space matters most in a code, because the code is part of the area's permanent key.
pub fn presence(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.trim())
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        Value::Number(number) if number.is_i64() || number.is_u64() => Some(number.to_string()),
        // A host can make serde_json keep a number's own spelling. A key must not depend on it.
        Value::Number(number) => {
            serde_json::Number::from_f64(number.as_f64()?).map(|number| number.to_string())
        }
        _ => None,
    }
}

/// `presence` for a value that becomes part of a key. A number too large to be exact is an error,
/// because two of them could give the same key.
pub(super) fn code(payload: &Map<String, Value>, field: &str) -> Result<Option<String>, String> {
    let value = payload.get(field);
    if let Some(Value::Number(number)) = value
        && !number.is_i64()
        && !number.is_u64()
        && number
            .as_f64()
            .is_none_or(|number| number.abs() >= 9_007_199_254_740_992.0)
    {
        return Err(format!(
            "the code {number} in {field:?} is too large to be exact as a number; it has to be \
             text"
        ));
    }
    Ok(presence(value))
}

/// An option that holds one string.
pub fn option_str<'a>(
    options: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, String> {
    match options.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(other) => Err(format!("{key} must be a string, got: {other}")),
    }
}

/// An option that holds a list of strings. Empty when it is absent.
pub fn option_str_list(options: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = options.get(key) else {
        return Ok(Vec::new());
    };
    let strings = value.as_array().and_then(|items| {
        items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
    });
    strings.ok_or_else(|| format!("{key} must be a list of strings, got: {value}"))
}

/// An option that says which payload fields hold codes: a list of
/// `{"type": <code type>, <field_key>: <payload field>}`. Gives each type with its field.
pub fn option_code_fields(
    options: &Map<String, Value>,
    key: &str,
    field_key: &str,
) -> Result<Vec<(String, String)>, String> {
    let Some(value) = options.get(key) else {
        return Ok(Vec::new());
    };
    let pairs = value.as_array().and_then(|items| {
        items
            .iter()
            .map(|item| {
                let text = |key: &str| Some(item.get(key)?.as_str()?.to_string());
                Some((text("type")?, text(field_key)?))
            })
            .collect::<Option<Vec<_>>>()
    });
    pairs.ok_or_else(|| {
        format!("{key} must be a list of objects with a \"type\" and a {field_key:?}, got: {value}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn options(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn presence_trims_and_drops_blank() {
        assert_eq!(presence(Some(&json!("  06075 "))), Some("06075".into()));
        assert_eq!(presence(Some(&json!("   "))), None);
        assert_eq!(presence(Some(&json!(6075))), Some("6075".into()));
        assert_eq!(presence(Some(&json!(1.5))), Some("1.5".into()));
        let spelled: Value = serde_json::from_str("1.50").unwrap();
        assert_eq!(presence(Some(&spelled)), Some("1.5".into()));
        assert_eq!(presence(Some(&json!(true))), None);
        assert_eq!(presence(Some(&json!(null))), None);
        assert_eq!(presence(Some(&json!(["a"]))), None);
        assert_eq!(presence(None), None);
    }

    #[test]
    fn options_name_themselves_when_wrong() {
        let options = options(json!({"a": "x", "list": ["x", "y"], "mixed": ["x", 1]}));
        assert_eq!(option_str(&options, "a"), Ok(Some("x")));
        assert_eq!(option_str(&options, "none"), Ok(None));
        assert!(
            option_str(&options, "list")
                .unwrap_err()
                .starts_with("list ")
        );
        assert_eq!(option_str_list(&options, "list").unwrap(), ["x", "y"]);
        assert_eq!(option_str_list(&options, "none").unwrap(), [""; 0]);
        for key in ["a", "mixed"] {
            assert!(option_str_list(&options, key).unwrap_err().starts_with(key));
        }
    }

    #[test]
    fn code_fields_are_objects_not_pairs() {
        let read = |value: Value| {
            let options = options(json!({"code_properties": value}));
            option_code_fields(&options, "code_properties", "property")
        };
        assert_eq!(
            read(json!([{"type": "fips", "property": "GEOID"}])).unwrap(),
            [("fips".to_string(), "GEOID".to_string())]
        );
        for wrong in [
            json!([["fips", "GEOID"]]),
            json!([{"type": "fips", "column": "GEOID"}]),
            json!({"type": "fips", "property": "GEOID"}),
        ] {
            assert!(
                read(wrong)
                    .unwrap_err()
                    .starts_with("code_properties must be")
            );
        }
        assert_eq!(
            option_code_fields(&Map::new(), "code_properties", "property").unwrap(),
            []
        );
    }
}
