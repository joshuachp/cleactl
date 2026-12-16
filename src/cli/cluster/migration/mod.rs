//! Kubernetes CR migration helper utilities (`CopyIfExists`, `Quantity` summation,
//! `EnvVar` merging, Cassandra node parsing, YAML dump).

pub mod v1alpha3_to_v2alpha1;

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use eyre::{Context, eyre};
use indexmap::IndexMap;
use serde_json::{Map, Value};

use crate::config::yaml::json_to_yaml_string;

/// Looks up a nested field in `obj` by path segments.
pub fn get_nested<'a>(obj: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let mut cur: &Value = obj.get(*path.first()?)?;
    for seg in &path[1..] {
        cur = cur.as_object()?.get(*seg)?;
    }
    if cur.is_null() { None } else { Some(cur) }
}

/// Inserts a value at a nested path in `dest`, creating intermediate JSON objects as needed.
pub fn set_nested(dest: &mut Map<String, Value>, path: &[&str], val: Value) {
    let Some((&first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        dest.insert(first.to_string(), val);
        return;
    }
    let entry = dest
        .entry(first.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(map) = entry.as_object_mut() {
        set_nested(map, rest, val);
    }
}

/// Copies a non-null field from `source` at `s_path` into `dest` at `d_path`.
pub fn copy_if_exists(
    source: &Map<String, Value>,
    dest: &mut Map<String, Value>,
    s_path: &[&str],
    d_path: &[&str],
) {
    if let Some(val) = get_nested(source, s_path) {
        set_nested(dest, d_path, val.clone());
    }
}

/// Parses `spec.cassandra.nodes` comma-separated `"host[:port]"` string into
/// `[{"host": <str>, "port": <i64>}, ...]` with default port `9042`.
pub fn parse_cassandra_str_nodes(old_spec: &Map<String, Value>) -> Vec<Value> {
    let Some(nodes_str) = old_spec.get("nodes").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    for raw in nodes_str.split(',') {
        let entry = raw.trim();
        if entry.is_empty() {
            continue;
        }
        let (host, port) = if let Some((h, p)) = entry.split_once(':') {
            let Ok(port_num) = p.trim().parse::<i64>() else {
                return Vec::new();
            };
            (h.trim(), port_num)
        } else {
            (entry, 9042i64)
        };
        if host.is_empty() {
            continue;
        }
        let mut obj = Map::new();
        obj.insert("host".to_string(), Value::String(host.to_string()));
        obj.insert("port".to_string(), Value::Number(port.into()));
        nodes.push(Value::Object(obj));
    }
    nodes
}

/// Merges two Kubernetes `additionalEnv` arrays; `backend` wins on duplicate `name`.
pub fn merge_additional_env(api_env: &[Value], backend_env: &[Value]) -> Vec<Value> {
    let backend_names: HashSet<&str> = backend_env
        .iter()
        .filter_map(|v| v.get("name").and_then(Value::as_str))
        .collect();

    let mut merged = Vec::new();
    for item in api_env {
        if let Some(name) = item.get("name").and_then(Value::as_str)
            && !backend_names.contains(name)
        {
            merged.push(item.clone());
        }
    }
    merged.extend(backend_env.iter().cloned());
    merged
}

/// Parsed Kubernetes `resource.Quantity` stored at fixed milli-precision (`value_milli = mantissa * 1000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KubeQuantity {
    /// Value scaled by 1000 (for milli-units) or exact bytes when binary SI.
    milli: i128,
    is_binary: bool,
}

impl KubeQuantity {
    fn parse(raw: &str) -> eyre::Result<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(eyre!("empty quantity"));
        }

        // Check binary SI suffixes first
        let binary_suffixes: &[(&str, i128)] = &[
            ("Ki", 1024),
            ("Mi", 1024_i128.pow(2)),
            ("Gi", 1024_i128.pow(3)),
            ("Ti", 1024_i128.pow(4)),
            ("Pi", 1024_i128.pow(5)),
            ("Ei", 1024_i128.pow(6)),
        ];
        for (suf, mult) in binary_suffixes {
            if let Some(num_str) = s.strip_suffix(suf) {
                let milli = parse_decimal_scaled(num_str, *mult * 1000)?;
                return Ok(Self {
                    milli,
                    is_binary: true,
                });
            }
        }

        // Decimal SI suffixes
        let decimal_suffixes: &[(&str, i128, bool)] = &[
            ("n", 1, true),  // 1e-9 -> divide by 1e6 for milli
            ("u", 1, false), // 1e-6 -> divide by 1e3 for milli
            ("m", 1, false), // 1e-3 -> 1 milli
            ("k", 1_000_000, false),
            ("M", 1_000_000_000, false),
            ("G", 1_000_000_000_000, false),
            ("T", 1_000_000_000_000_000, false),
            ("P", 1_000_000_000_000_000_000, false),
            ("E", 1_000_000_000_000_000_000_000, false),
        ];

        for &(suf, scale, _nano) in decimal_suffixes {
            if let Some(num_str) = s.strip_suffix(suf) {
                let milli = match suf {
                    "n" => parse_decimal_scaled(num_str, 1)? / 1_000_000,
                    "u" => parse_decimal_scaled(num_str, 1)? / 1_000,
                    "m" => parse_decimal_scaled(num_str, 1)?,
                    _ => parse_decimal_scaled(num_str, scale)?,
                };
                return Ok(Self {
                    milli,
                    is_binary: false,
                });
            }
        }

        // Plain number (supports scientific notation like 1e3)
        if let Some((base, exp_str)) = s.split_once(['e', 'E']) {
            let exp: i32 = exp_str.parse().wrap_err("invalid exponent")?;
            let base_milli = parse_decimal_scaled(base, 1000)?;
            let scaled = if exp >= 0 {
                base_milli
                    .checked_mul(10_i128.pow(exp as u32))
                    .ok_or_else(|| eyre!("quantity overflow"))?
            } else {
                base_milli / 10_i128.pow((-exp) as u32)
            };
            return Ok(Self {
                milli: scaled,
                is_binary: false,
            });
        }

        let milli = parse_decimal_scaled(s, 1000)?;
        Ok(Self {
            milli,
            is_binary: false,
        })
    }

    fn add(self, other: Self) -> Self {
        Self {
            milli: self.milli + other.milli,
            is_binary: self.is_binary && other.is_binary,
        }
    }

    fn format(self) -> String {
        if self.milli == 0 {
            return "0".to_string();
        }
        if self.is_binary && self.milli % 1000 == 0 {
            let bytes = self.milli / 1000;
            for (suf, mult) in [
                ("Ei", 1024_i128.pow(6)),
                ("Pi", 1024_i128.pow(5)),
                ("Ti", 1024_i128.pow(4)),
                ("Gi", 1024_i128.pow(3)),
                ("Mi", 1024_i128.pow(2)),
                ("Ki", 1024_i128),
            ] {
                if bytes % mult == 0 {
                    return format!("{}{suf}", bytes / mult);
                }
            }
            return bytes.to_string();
        }

        if self.milli % 1000 == 0 {
            let units = self.milli / 1000;
            for (suf, mult) in [
                ("E", 1000_i128.pow(6)),
                ("P", 1000_i128.pow(5)),
                ("T", 1000_i128.pow(4)),
                ("G", 1000_i128.pow(3)),
                ("M", 1000_i128.pow(2)),
                ("k", 1000_i128),
            ] {
                if units % mult == 0 && units.abs() >= mult {
                    return format!("{}{suf}", units / mult);
                }
            }
            return units.to_string();
        }

        format!("{}m", self.milli)
    }
}

fn parse_decimal_scaled(s: &str, scale: i128) -> eyre::Result<i128> {
    let s = s.trim();
    if let Some((int_part, frac_part)) = s.split_once('.') {
        let sign = if int_part.starts_with('-') { -1 } else { 1 };
        let int_abs: i128 = if int_part.is_empty() || int_part == "-" || int_part == "+" {
            0
        } else {
            int_part.parse::<i128>()?.abs()
        };
        let frac_digits = frac_part.trim();
        let frac_num: i128 = if frac_digits.is_empty() {
            0
        } else {
            frac_digits.parse()?
        };
        let denom = 10_i128.pow(frac_digits.len() as u32);
        Ok(sign * (int_abs * scale + (frac_num * scale) / denom))
    } else {
        let n: i128 = s.parse()?;
        Ok(n * scale)
    }
}

/// Sums Kubernetes `ResourceRequirements` (`limits` and `requests` maps).
pub fn sum_resource_requirements(
    a: &Map<String, Value>,
    b: &Map<String, Value>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for section in ["limits", "requests"] {
        let mut combined: IndexMap<String, KubeQuantity> = IndexMap::new();
        for src in [a, b] {
            if let Some(sec_obj) = src.get(section).and_then(Value::as_object) {
                for (k, v) in sec_obj {
                    let q_str = match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    };
                    if let Ok(q) = KubeQuantity::parse(&q_str) {
                        combined
                            .entry(k.clone())
                            .and_modify(|existing| *existing = existing.add(q))
                            .or_insert(q);
                    }
                }
            }
        }
        if !combined.is_empty() {
            let mut sec_map = Map::new();
            for (k, q) in combined {
                sec_map.insert(k, Value::String(q.format()));
            }
            out.insert(section.to_string(), Value::Object(sec_map));
        }
    }
    out
}

/// Writes a Kubernetes resource JSON object as a YAML file.
pub fn dump_resource_to_yaml_file(resource: &Value, filepath: &Path) -> eyre::Result<()> {
    let yaml_str = json_to_yaml_string(resource)?;
    fs::write(filepath, yaml_str)
        .wrap_err_with(|| format!("failed to write YAML file {}", filepath.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sum_resource_requirements() {
        let a: Map<String, Value> = serde_json::from_str(
            r#"{
                "limits": { "cpu": "500m", "memory": "512Mi" },
                "requests": { "cpu": "250m", "memory": "256Mi" }
            }"#,
        )
        .unwrap();
        let b: Map<String, Value> = serde_json::from_str(
            r#"{
                "limits": { "cpu": "1500m", "memory": "512Mi" },
                "requests": { "cpu": "250m", "memory": "1Gi" }
            }"#,
        )
        .unwrap();
        let summed = sum_resource_requirements(&a, &b);
        assert_eq!(summed["limits"]["cpu"], "2");
        assert_eq!(summed["limits"]["memory"], "1Gi");
        assert_eq!(summed["requests"]["cpu"], "500m");
        assert_eq!(summed["requests"]["memory"], "1280Mi");
    }

    #[test]
    fn test_parse_cassandra_str_nodes() {
        let spec: Map<String, Value> =
            serde_json::from_str(r#"{"nodes": "db1:9042, db2 , db3:9142"}"#).unwrap();
        let parsed = parse_cassandra_str_nodes(&spec);
        assert_eq!(
            Value::Array(parsed),
            serde_json::json!([
                {"host": "db1", "port": 9042},
                {"host": "db2", "port": 9042},
                {"host": "db3", "port": 9142}
            ])
        );
    }

    #[test]
    fn test_merge_additional_env() {
        let api = vec![
            serde_json::json!({"name": "FOO", "value": "from_api"}),
            serde_json::json!({"name": "ONLY_API", "value": "1"}),
        ];
        let backend = vec![
            serde_json::json!({"name": "FOO", "value": "from_backend"}),
            serde_json::json!({"name": "ONLY_BACKEND", "value": "2"}),
        ];
        let merged = merge_additional_env(&api, &backend);
        assert_eq!(
            Value::Array(merged),
            serde_json::json!([
                {"name": "ONLY_API", "value": "1"},
                {"name": "FOO", "value": "from_backend"},
                {"name": "ONLY_BACKEND", "value": "2"}
            ])
        );
    }
}
