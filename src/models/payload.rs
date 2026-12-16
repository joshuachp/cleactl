//! AppEngine data payload parsing and datetime utilities.

use std::str::FromStr;

use astarte_interfaces::schema::MappingType;
use astarte_interfaces::{Interface, InterfaceMapping, MappingPath};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eyre::{Context, eyre};
use jiff::Timestamp;
use jiff::civil::{Date, DateTime as CivilDateTime};
use jiff::fmt::rfc2822;
use jiff::tz::TimeZone;
use serde_json::{Map, Number, Value};

/// Parses a `MappingType` from its Astarte string name (e.g. `"double"`, `"integerarray"`).
pub fn parse_mapping_type(s: &str) -> eyre::Result<MappingType> {
    match s {
        "double" => Ok(MappingType::Double),
        "integer" => Ok(MappingType::Integer),
        "boolean" => Ok(MappingType::Boolean),
        "longinteger" => Ok(MappingType::LongInteger),
        "string" => Ok(MappingType::String),
        "binaryblob" => Ok(MappingType::BinaryBlob),
        "datetime" => Ok(MappingType::DateTime),
        "doublearray" => Ok(MappingType::DoubleArray),
        "integerarray" => Ok(MappingType::IntegerArray),
        "booleanarray" => Ok(MappingType::BooleanArray),
        "longintegerarray" => Ok(MappingType::LongIntegerArray),
        "stringarray" => Ok(MappingType::StringArray),
        "binaryblobarray" => Ok(MappingType::BinaryBlobArray),
        "datetimearray" => Ok(MappingType::DateTimeArray),
        _ => Err(eyre!("invalid payload type '{s}'")),
    }
}

/// Parses a boolean value using Go `strconv.ParseBool` semantics.
pub fn parse_go_bool(s: &str) -> eyre::Result<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(false),
        _ => Err(eyre!("invalid boolean value '{s}'")),
    }
}

/// Parses a flexible date/time string, mirroring `araddon/dateparse`.
///
/// When `default_local` is `true` (matching `dateparse.ParseLocal`), naive timestamps without a
/// timezone offset are interpreted in the local timezone before converting to UTC; otherwise they
/// are interpreted in UTC (matching `dateparse.ParseAny`).
pub fn parse_datetime(s: &str, default_local: bool) -> eyre::Result<Timestamp> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(eyre!("empty datetime string"));
    }

    // 1. Offset-aware formats
    if let Ok(ts) = Timestamp::from_str(trimmed) {
        return Ok(ts);
    }
    if let Ok(zdt) = rfc2822::parse(trimmed) {
        return Ok(zdt.timestamp());
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%d %H:%M:%S%.f %:z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S %:z",
        "%Y-%m-%d %H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%:z",
        "%Y/%m/%d %H:%M:%S %z",
        "%Y/%m/%d %H:%M:%S %:z",
        "%Y/%m/%d %H:%M:%S%z",
        "%Y/%m/%d %H:%M:%S%:z",
    ] {
        if let Ok(ts) = Timestamp::strptime(fmt, trimmed) {
            return Ok(ts);
        }
    }

    // Handle trailing " UTC"
    if let Some(stripped) = trimmed.strip_suffix(" UTC")
        && let Ok(naive) = parse_naive_datetime(stripped)
    {
        return naive
            .to_zoned_datetime(TimeZone::UTC)
            .map(|zdt| zdt.timestamp())
            .wrap_err("invalid UTC datetime");
    }

    let default_tz = || {
        if default_local {
            TimeZone::system()
        } else {
            TimeZone::UTC
        }
    };

    // 2. Naive datetime formats
    if let Ok(naive) = parse_naive_datetime(trimmed) {
        return naive
            .to_zoned_datetime(default_tz())
            .map(|zdt| zdt.timestamp())
            .wrap_err_with(|| format!("ambiguous or invalid datetime '{trimmed}'"));
    }

    // 3. Date-only formats
    for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%m/%d/%Y", "%d-%m-%Y"] {
        if let Ok(date) = Date::strptime(fmt, trimmed) {
            return date
                .to_zoned_datetime(default_tz())
                .map(|zdt| zdt.timestamp())
                .wrap_err_with(|| format!("invalid date '{trimmed}'"));
        }
    }

    // 4. Numeric Unix timestamps (seconds or milliseconds)
    if let Ok(ts) = trimmed.parse::<i64>() {
        // Heuristic: >= 1e11 treated as milliseconds, else seconds (matches dateparse)
        if ts.abs() >= 100_000_000_000 {
            if let Ok(dt) = Timestamp::from_millisecond(ts) {
                return Ok(dt);
            }
        } else if let Ok(dt) = Timestamp::from_second(ts) {
            return Ok(dt);
        }
    }

    Err(eyre!("could not parse datetime '{s}'"))
}

fn parse_naive_datetime(s: &str) -> eyre::Result<CivilDateTime> {
    let trimmed = s.trim();
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y/%m/%d %H:%M:%S%.f",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %I:%M:%S %p",
        "%m/%d/%Y %I:%M %p",
    ] {
        if let Ok(naive) = CivilDateTime::strptime(fmt, trimmed) {
            return Ok(naive);
        }
    }
    Err(eyre!("not a naive datetime"))
}

/// Parses a CLI string payload for a single Astarte mapping type into a JSON [`Value`] ready for
/// Astarte's AppEngine REST API.
pub fn parse_send_data_payload(payload: &str, mapping_type: MappingType) -> eyre::Result<Value> {
    match mapping_type {
        MappingType::String => Ok(Value::String(payload.to_string())),
        MappingType::Double => {
            let v: f64 = payload
                .trim()
                .parse()
                .wrap_err_with(|| format!("invalid double value '{payload}'"))?;
            let num = Number::from_f64(v)
                .ok_or_else(|| eyre!("double value '{payload}' cannot be NaN or Infinity"))?;
            Ok(Value::Number(num))
        }
        MappingType::Integer => {
            let v: i32 = payload
                .trim()
                .parse()
                .wrap_err_with(|| format!("invalid integer value '{payload}'"))?;
            Ok(Value::Number(Number::from(v)))
        }
        MappingType::LongInteger => {
            let v: i64 = payload
                .trim()
                .parse()
                .wrap_err_with(|| format!("invalid longinteger value '{payload}'"))?;
            Ok(Value::Number(Number::from(v)))
        }
        MappingType::Boolean => {
            let v = parse_go_bool(payload.trim())?;
            Ok(Value::Bool(v))
        }
        MappingType::BinaryBlob => {
            // Validate base64 encoding; Astarte AppEngine JSON expects base64 string.
            STANDARD
                .decode(payload.trim())
                .wrap_err("binaryblob must be valid base64")?;
            Ok(Value::String(payload.trim().to_string()))
        }
        MappingType::DateTime => {
            let dt = parse_datetime(payload, false)?;
            Ok(Value::String(dt.to_string()))
        }
        MappingType::DoubleArray => parse_array_payload(payload, MappingType::Double),
        MappingType::IntegerArray => parse_array_payload(payload, MappingType::Integer),
        MappingType::LongIntegerArray => parse_array_payload(payload, MappingType::LongInteger),
        MappingType::BooleanArray => parse_array_payload(payload, MappingType::Boolean),
        MappingType::StringArray => parse_array_payload(payload, MappingType::String),
        MappingType::BinaryBlobArray => parse_array_payload(payload, MappingType::BinaryBlob),
        MappingType::DateTimeArray => parse_array_payload(payload, MappingType::DateTime),
    }
}

fn parse_array_payload(payload: &str, elem_type: MappingType) -> eyre::Result<Value> {
    let trimmed = payload.trim();
    if trimmed == "[]" {
        return Ok(Value::Array(Vec::new()));
    }
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err(eyre!("array payload must be enclosed in '[' and ']'"));
    }

    // Try JSON array parsing first so quoted strings with commas/spaces work cleanly.
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed) {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let coerced = coerce_json_value(&item, elem_type)?;
            out.push(coerced);
        }
        return Ok(Value::Array(out));
    }

    // Fallback: astartectl-style unquoted comma-separated values inside [ ... ]
    let inner = &trimmed[1..trimmed.len() - 1];
    if inner.trim().is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let mut out = Vec::new();
    for part in inner.split(',') {
        let part = part.trim();
        let val = parse_send_data_payload(part, elem_type)?;
        out.push(val);
    }
    Ok(Value::Array(out))
}

/// Validates and coerces an already-parsed JSON value against an Astarte `MappingType`.
pub fn coerce_json_value(val: &Value, mapping_type: MappingType) -> eyre::Result<Value> {
    match mapping_type {
        MappingType::Double => {
            if let Some(f) = val.as_f64() {
                let n = Number::from_f64(f).ok_or_else(|| eyre!("invalid float"))?;
                Ok(Value::Number(n))
            } else if let Some(s) = val.as_str() {
                parse_send_data_payload(s, MappingType::Double)
            } else {
                Err(eyre!("expected double, got {val}"))
            }
        }
        MappingType::Integer => {
            if let Some(i) = val.as_i64() {
                let v = i32::try_from(i).wrap_err("integer out of i32 range")?;
                Ok(Value::Number(Number::from(v)))
            } else if let Some(f) = val.as_f64() {
                if f.fract() != 0.0 || f < f64::from(i32::MIN) || f > f64::from(i32::MAX) {
                    return Err(eyre!("invalid integer {f}"));
                }
                Ok(Value::Number(Number::from(f as i32)))
            } else if let Some(s) = val.as_str() {
                parse_send_data_payload(s, MappingType::Integer)
            } else {
                Err(eyre!("expected integer, got {val}"))
            }
        }
        MappingType::LongInteger => {
            if let Some(i) = val.as_i64() {
                Ok(Value::Number(Number::from(i)))
            } else if let Some(f) = val.as_f64() {
                if f.fract() != 0.0 {
                    return Err(eyre!("invalid longinteger {f}"));
                }
                Ok(Value::Number(Number::from(f as i64)))
            } else if let Some(s) = val.as_str() {
                parse_send_data_payload(s, MappingType::LongInteger)
            } else {
                Err(eyre!("expected longinteger, got {val}"))
            }
        }
        MappingType::Boolean => {
            if let Some(b) = val.as_bool() {
                Ok(Value::Bool(b))
            } else if let Some(s) = val.as_str() {
                parse_send_data_payload(s, MappingType::Boolean)
            } else {
                Err(eyre!("expected boolean, got {val}"))
            }
        }
        MappingType::String => {
            if let Some(s) = val.as_str() {
                Ok(Value::String(s.to_string()))
            } else {
                Err(eyre!("expected string, got {val}"))
            }
        }
        MappingType::BinaryBlob => {
            let s = val
                .as_str()
                .ok_or_else(|| eyre!("expected base64 string for binaryblob, got {val}"))?;
            parse_send_data_payload(s, MappingType::BinaryBlob)
        }
        MappingType::DateTime => {
            let s = val
                .as_str()
                .ok_or_else(|| eyre!("expected datetime string, got {val}"))?;
            parse_send_data_payload(s, MappingType::DateTime)
        }
        MappingType::DoubleArray => coerce_json_array(val, MappingType::Double),
        MappingType::IntegerArray => coerce_json_array(val, MappingType::Integer),
        MappingType::LongIntegerArray => coerce_json_array(val, MappingType::LongInteger),
        MappingType::BooleanArray => coerce_json_array(val, MappingType::Boolean),
        MappingType::StringArray => coerce_json_array(val, MappingType::String),
        MappingType::BinaryBlobArray => coerce_json_array(val, MappingType::BinaryBlob),
        MappingType::DateTimeArray => coerce_json_array(val, MappingType::DateTime),
    }
}

fn coerce_json_array(val: &Value, elem_type: MappingType) -> eyre::Result<Value> {
    let arr = val
        .as_array()
        .ok_or_else(|| eyre!("expected array, got {val}"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(coerce_json_value(item, elem_type)?);
    }
    Ok(Value::Array(out))
}

/// Parses an aggregate JSON object payload, validating and coercing each field against the
/// interface mappings when `skip_rm_checks` is `false`.
pub fn parse_aggregate_payload(
    payload: &str,
    iface: &Interface,
    base_path: &str,
    skip_rm_checks: bool,
) -> eyre::Result<Value> {
    let obj: Map<String, Value> =
        serde_json::from_str(payload).wrap_err("aggregate payload must be a valid JSON object")?;

    if skip_rm_checks {
        return Ok(Value::Object(obj));
    }

    let ds_obj = iface.as_datastream_object().ok_or_else(|| {
        eyre!(
            "interface {} is not an aggregate datastream",
            iface.interface_name()
        )
    })?;

    let base_trimmed = base_path.trim_end_matches('/');
    let base_check = if base_trimmed.is_empty() {
        "/"
    } else {
        base_trimmed
    };
    let base_mapping_path = MappingPath::try_from(base_check)
        .wrap_err_with(|| format!("invalid object base path '{base_path}'"))?;
    if !ds_obj.is_object_path(&base_mapping_path) {
        return Err(eyre!(
            "path '{base_path}' does not match object interface {}",
            iface.interface_name()
        ));
    }

    let mut out = Map::new();
    for (k, v) in obj {
        let mapping = ds_obj
            .mapping(&k)
            .ok_or_else(|| eyre!("mapping field '{k}' not found in interface"))?;
        let coerced = coerce_json_value(&v, mapping.mapping_type())?;
        out.insert(k, coerced);
    }

    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn test_scalar_payloads() {
        assert_eq!(
            parse_send_data_payload("42", MappingType::Integer).unwrap(),
            Value::Number(42.into())
        );
        assert_eq!(
            parse_send_data_payload("3.5", MappingType::Double).unwrap(),
            serde_json::json!(3.5)
        );
        assert_eq!(
            parse_send_data_payload("true", MappingType::Boolean).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            parse_send_data_payload("hello", MappingType::String).unwrap(),
            Value::String("hello".into())
        );
        assert_eq!(
            parse_send_data_payload("aGVsbG8=", MappingType::BinaryBlob).unwrap(),
            Value::String("aGVsbG8=".into())
        );
        assert!(parse_send_data_payload("not-base64!", MappingType::BinaryBlob).is_err());
        assert_eq!(
            parse_send_data_payload("2024-01-15T12:00:00Z", MappingType::DateTime).unwrap(),
            Value::String("2024-01-15T12:00:00Z".into())
        );
    }

    #[test]
    fn test_parse_datetime_formats() {
        let expected = Timestamp::from_str("2024-01-15T12:30:45Z").unwrap();

        // RFC 3339 / offset
        assert_eq!(
            parse_datetime("2024-01-15T12:30:45Z", false).unwrap(),
            expected
        );
        assert_eq!(
            parse_datetime("2024-01-15T14:30:45+02:00", false).unwrap(),
            expected
        );
        // RFC 2822
        assert_eq!(
            parse_datetime("Mon, 15 Jan 2024 12:30:45 +0000", false).unwrap(),
            expected
        );
        // Space-separated with offset and UTC suffix
        assert_eq!(
            parse_datetime("2024-01-15 12:30:45 +0000", false).unwrap(),
            expected
        );
        assert_eq!(
            parse_datetime("2024-01-15 12:30:45 +00:00", false).unwrap(),
            expected
        );
        assert_eq!(
            parse_datetime("2024-01-15 12:30:45 UTC", false).unwrap(),
            expected
        );
        // Naive UTC
        assert_eq!(
            parse_datetime("2024-01-15 12:30:45", false).unwrap(),
            expected
        );
        assert_eq!(
            parse_datetime("2024/01/15 12:30:45", false).unwrap(),
            expected
        );
        assert_eq!(
            parse_datetime("01/15/2024 12:30:45 PM", false).unwrap(),
            expected
        );
        // Date-only
        let midnight = Timestamp::from_str("2024-01-15T00:00:00Z").unwrap();
        assert_eq!(parse_datetime("2024-01-15", false).unwrap(), midnight);
        assert_eq!(parse_datetime("15-01-2024", false).unwrap(), midnight);
        // Local timezone conversion does not error
        assert!(parse_datetime("2024-01-15 12:30:45", true).is_ok());
        assert!(parse_datetime("2024-01-15", true).is_ok());
        // Unix seconds and milliseconds
        assert_eq!(parse_datetime("1705321845", false).unwrap(), expected);
        assert_eq!(parse_datetime("1705321845000", false).unwrap(), expected);
    }

    #[test]
    fn test_array_payloads() {
        assert_eq!(
            parse_send_data_payload("[]", MappingType::IntegerArray).unwrap(),
            serde_json::json!([])
        );
        assert_eq!(
            parse_send_data_payload("[1, 2, 3]", MappingType::IntegerArray).unwrap(),
            serde_json::json!([1, 2, 3])
        );
        assert_eq!(
            parse_send_data_payload("[foo, bar]", MappingType::StringArray).unwrap(),
            serde_json::json!(["foo", "bar"])
        );
        assert_eq!(
            parse_send_data_payload(r#"["a, b", "c"]"#, MappingType::StringArray).unwrap(),
            serde_json::json!(["a, b", "c"])
        );
    }

    #[test]
    fn test_aggregate_payload() {
        let iface_json = r#"{
            "interface_name": "org.astarte-platform.test.Object",
            "version_major": 0,
            "version_minor": 1,
            "type": "datastream",
            "ownership": "server",
            "aggregation": "object",
            "mappings": [
                { "endpoint": "/%{sensor}/val", "type": "double" },
                { "endpoint": "/%{sensor}/raw", "type": "binaryblob" }
            ]
        }"#;
        let iface = Interface::from_str(iface_json).unwrap();
        let res = parse_aggregate_payload(r#"{"val": 12.5, "raw": "AQID"}"#, &iface, "/s1", false)
            .unwrap();
        assert_eq!(res, serde_json::json!({"val": 12.5, "raw": "AQID"}));
        assert!(parse_aggregate_payload(r#"{"raw": "bad!"}"#, &iface, "/s1", false).is_err());
    }
}
