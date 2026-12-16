//! Astarte Trigger schema and validation.

use std::collections::BTreeMap;

use eyre::{Context, eyre};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Astarte Trigger definition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AstarteTrigger {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    pub action: Value,
    pub simple_triggers: Vec<SimpleTrigger>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Simple trigger entry inside an [`AstarteTrigger`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SimpleTrigger {
    #[serde(rename = "type")]
    pub trigger_type: String,
    pub on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_major: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_match_operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

const VALID_DATA_ON: &[&str] = &[
    "incoming_data",
    "value_change",
    "value_change_applied",
    "path_created",
    "path_removed",
    "value_stored",
];

const VALID_DEVICE_ON: &[&str] = &[
    "device_connected",
    "device_disconnected",
    "device_registered",
    "device_error",
    "incoming_introspection",
    "interface_added",
    "interface_removed",
    "interface_minor_updated",
];

const VALID_OPERATORS: &[&str] = &[
    "*",
    "==",
    "!=",
    ">",
    ">=",
    "<",
    "<=",
    "contains",
    "not_contains",
];

impl AstarteTrigger {
    /// Parses a trigger JSON string and validates it.
    pub fn parse_str(content: &str) -> eyre::Result<Self> {
        let trigger: Self = serde_json::from_str(content).wrap_err("invalid trigger JSON")?;
        trigger.validate()?;
        Ok(trigger)
    }

    /// Parses and validates a trigger JSON file.
    pub fn parse_from_file(path: &std::path::Path) -> eyre::Result<Self> {
        let content = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read trigger file {}", path.display()))?;
        Self::parse_str(&content)
    }

    /// Validates trigger fields according to Astarte trigger rules.
    pub fn validate(&self) -> eyre::Result<()> {
        if self.name.trim().is_empty() {
            return Err(eyre!("trigger name cannot be empty"));
        }

        if let Some(policy) = &self.policy
            && policy.trim().is_empty()
        {
            return Err(eyre!("trigger policy cannot be empty if specified"));
        }

        if self.simple_triggers.is_empty() {
            return Err(eyre!("simple_triggers cannot be empty"));
        }

        self.validate_action()?;

        for (idx, st) in self.simple_triggers.iter().enumerate() {
            st.validate()
                .wrap_err_with(|| format!("invalid simple_triggers[{idx}]"))?;
        }

        Ok(())
    }

    fn validate_action(&self) -> eyre::Result<()> {
        let obj = self
            .action
            .as_object()
            .ok_or_else(|| eyre!("trigger action must be a JSON object"))?;

        let has_http = obj.get("http_url").and_then(Value::as_str).is_some();
        let has_amqp = obj.get("amqp_exchange").and_then(Value::as_str).is_some();

        if !has_http && !has_amqp {
            return Err(eyre!(
                "trigger action must specify either 'http_url' or 'amqp_exchange'"
            ));
        }
        if has_http && has_amqp {
            return Err(eyre!(
                "trigger action cannot specify both 'http_url' and 'amqp_exchange'"
            ));
        }

        if let Some(http_url) = obj.get("http_url").and_then(Value::as_str) {
            url::Url::parse(http_url)
                .wrap_err_with(|| format!("invalid action.http_url: {http_url}"))?;
            if let Some(method) = obj.get("http_method").and_then(Value::as_str) {
                let lower = method.to_ascii_lowercase();
                if !matches!(lower.as_str(), "post" | "put" | "patch" | "delete" | "get") {
                    return Err(eyre!("invalid action.http_method: {method}"));
                }
            }
        }

        if let Some(template_type) = obj.get("template_type").and_then(Value::as_str)
            && !matches!(template_type, "mustache" | "plaintext")
        {
            return Err(eyre!("invalid action.template_type: {template_type}"));
        }

        Ok(())
    }
}

impl SimpleTrigger {
    fn validate(&self) -> eyre::Result<()> {
        match self.trigger_type.as_str() {
            "data_trigger" => {
                if !VALID_DATA_ON.contains(&self.on.as_str()) {
                    return Err(eyre!("invalid 'on' value '{}' for data_trigger", self.on));
                }
                let iface = self
                    .interface_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| eyre!("data_trigger requires interface_name"))?;
                if iface != "*" && self.interface_major.is_none() {
                    return Err(eyre!(
                        "data_trigger requires interface_major when interface_name is not '*'"
                    ));
                }
                let match_path = self
                    .match_path
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| eyre!("data_trigger requires match_path"))?;
                if match_path != "/*" && !match_path.starts_with('/') {
                    return Err(eyre!("match_path must start with '/'"));
                }
                if let Some(op) = &self.value_match_operator {
                    if !VALID_OPERATORS.contains(&op.as_str()) {
                        return Err(eyre!("invalid value_match_operator '{op}'"));
                    }
                    if op != "*" && self.known_value.is_none() {
                        return Err(eyre!("value_match_operator '{op}' requires known_value"));
                    }
                }
            }
            "device_trigger" => {
                if !VALID_DEVICE_ON.contains(&self.on.as_str()) {
                    return Err(eyre!("invalid 'on' value '{}' for device_trigger", self.on));
                }
            }
            other => {
                return Err(eyre!(
                    "invalid simple_trigger type '{other}' (expected 'data_trigger' or 'device_trigger')"
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_data_trigger() {
        let json = r#"{
            "name": "test_trigger",
            "action": {
                "http_url": "https://example.com/hook",
                "http_method": "post"
            },
            "simple_triggers": [
                {
                    "type": "data_trigger",
                    "on": "incoming_data",
                    "interface_name": "org.astarte-platform.genericsensors.Values",
                    "interface_major": 1,
                    "match_path": "/streamTest/value",
                    "value_match_operator": ">",
                    "known_value": 0.6
                }
            ]
        }"#;
        let parsed = AstarteTrigger::parse_str(json).unwrap();
        assert_eq!(parsed.name, "test_trigger");
    }

    #[test]
    fn test_valid_device_trigger() {
        let json = r#"{
            "name": "conn_trigger",
            "action": {
                "amqp_exchange": "astarte_events",
                "amqp_routing_key": "events"
            },
            "simple_triggers": [
                {
                    "type": "device_trigger",
                    "on": "device_connected"
                }
            ]
        }"#;
        assert!(AstarteTrigger::parse_str(json).is_ok());
    }

    #[test]
    fn test_invalid_triggers() {
        assert!(AstarteTrigger::parse_str("{}").is_err());
        let bad_op = r#"{
            "name": "bad",
            "action": { "http_url": "https://example.com" },
            "simple_triggers": [{
                "type": "data_trigger",
                "on": "incoming_data",
                "interface_name": "com.example.Test",
                "interface_major": 0,
                "match_path": "/val",
                "value_match_operator": ">"
            }]
        }"#;
        assert!(AstarteTrigger::parse_str(bad_op).is_err());
    }
}
