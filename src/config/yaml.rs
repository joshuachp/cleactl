//! YAML <-> JSON conversion and typed YAML serialization/deserialization via `yaml-rust2`.

use eyre::{Context, eyre};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

/// Converts a [`yaml_rust2::Yaml`] node into a [`serde_json::Value`].
pub fn yaml_to_json(node: &Yaml) -> eyre::Result<Value> {
    match node {
        Yaml::Null | Yaml::BadValue => Ok(Value::Null),
        Yaml::Boolean(b) => Ok(Value::Bool(*b)),
        Yaml::Integer(i) => Ok(Value::Number(Number::from(*i))),
        Yaml::Real(s) => {
            if let Ok(f) = s.parse::<f64>()
                && let Some(num) = Number::from_f64(f)
            {
                return Ok(Value::Number(num));
            }
            Ok(Value::String(s.clone()))
        }
        Yaml::String(s) => Ok(Value::String(s.clone())),
        Yaml::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(yaml_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        Yaml::Hash(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let key = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(i) => i.to_string(),
                    Yaml::Boolean(b) => b.to_string(),
                    Yaml::Real(s) => s.clone(),
                    Yaml::Null => "null".to_string(),
                    other => {
                        return Err(eyre!("unsupported YAML map key: {other:?}"));
                    }
                };
                out.insert(key, yaml_to_json(v)?);
            }
            Ok(Value::Object(out))
        }
        Yaml::Alias(_) => Err(eyre!("unresolved YAML alias")),
    }
}

/// Converts a [`serde_json::Value`] into a [`yaml_rust2::Yaml`] node.
pub fn json_to_yaml(value: &Value) -> Yaml {
    match value {
        Value::Null => Yaml::Null,
        Value::Bool(b) => Yaml::Boolean(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Yaml::Integer(i)
            } else if let Some(u) = n.as_u64() {
                if let Ok(i) = i64::try_from(u) {
                    Yaml::Integer(i)
                } else {
                    Yaml::Real(u.to_string())
                }
            } else {
                Yaml::Real(n.to_string())
            }
        }
        Value::String(s) => Yaml::String(s.clone()),
        Value::Array(arr) => Yaml::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(obj) => {
            let mut map = Hash::new();
            for (k, v) in obj {
                map.insert(Yaml::String(k.clone()), json_to_yaml(v));
            }
            Yaml::Hash(map)
        }
    }
}

/// Parses a YAML string into a [`serde_json::Value`] (returns `Value::Object` empty if empty doc).
pub fn parse_yaml_to_json(content: &str) -> eyre::Result<Value> {
    let docs = YamlLoader::load_from_str(content).wrap_err("failed to parse YAML")?;
    match docs.first() {
        Some(doc) => yaml_to_json(doc),
        None => Ok(Value::Object(Map::new())),
    }
}

/// Deserializes a YAML string into a typed struct `T`.
pub fn from_yaml_str<T: DeserializeOwned>(content: &str) -> eyre::Result<T> {
    let json = parse_yaml_to_json(content)?;
    let normalized = if json.is_null() {
        Value::Object(Map::new())
    } else {
        json
    };
    serde_json::from_value(normalized).wrap_err("failed to deserialize YAML value")
}

/// Serializes a [`serde_json::Value`] as a YAML string with trailing newline.
pub fn json_to_yaml_string(value: &Value) -> eyre::Result<String> {
    let yaml = json_to_yaml(value);
    let mut out = String::new();
    {
        let mut emitter = YamlEmitter::new(&mut out);
        emitter.multiline_strings(true);
        emitter
            .dump(&yaml)
            .map_err(|e| eyre!("failed to emit YAML: {e}"))?;
    }
    let trimmed = out.strip_prefix("---\n").unwrap_or(&out);
    let mut result = trimmed.to_string();
    if !result.ends_with('\n') {
        result.push('\n');
    }
    Ok(result)
}

/// Serializes any `Serialize` value as a YAML string.
pub fn to_yaml_string<T: Serialize>(value: &T) -> eyre::Result<String> {
    let json = serde_json::to_value(value).wrap_err("failed to convert value to JSON")?;
    json_to_yaml_string(&json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sample {
        name: String,
        port: i64,
        enabled: bool,
        tags: Vec<String>,
    }

    #[test]
    fn test_yaml_roundtrip() {
        let s = Sample {
            name: "12345".into(),
            port: 9042,
            enabled: true,
            tags: vec!["a:b".into(), "true".into()],
        };
        let yaml_str = to_yaml_string(&s).unwrap();
        let parsed: Sample = from_yaml_str(&yaml_str).unwrap();
        assert_eq!(s, parsed);
    }

    #[test]
    fn test_empty_yaml_deserializes_to_default() {
        #[derive(Debug, Default, PartialEq, Deserialize)]
        struct EmptyOk {
            #[serde(default)]
            context: String,
        }
        let parsed: EmptyOk = from_yaml_str("").unwrap();
        assert_eq!(parsed, EmptyOk::default());
    }
}
