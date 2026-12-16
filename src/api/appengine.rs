//! AppEngine REST API client methods (devices, aliases, attributes, credentials, groups, stats,
//! snapshots, samples, datastream/property mutations).

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use eyre::{Context, eyre};
use indexmap::IndexMap;
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::AstarteService;
use super::{ApiData, AstarteClient, PaginatedResponse};
use crate::models::device_id;

/// How a device identifier string should be resolved in AppEngine endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceIdentifierType {
    Autodiscover,
    DeviceId,
    Alias,
}

impl DeviceIdentifierType {
    /// Parses `--force-id-type` value (`""`, `"device-id"`, `"alias"`).
    pub fn from_flag(identifier: &str, force_type: &str) -> eyre::Result<Self> {
        match force_type {
            "" => Ok(Self::Autodiscover),
            "device-id" => {
                if !device_id::is_valid(identifier) {
                    return Err(eyre!("{identifier} is not a valid Astarte Device ID"));
                }
                Ok(Self::DeviceId)
            }
            "alias" => Ok(Self::Alias),
            other => Err(eyre!(
                "{other} is not a valid Astarte Device Identifier type. Valid options are [device-id alias]"
            )),
        }
    }

    /// Resolves `Autodiscover` into `DeviceId` or `Alias` using `device_id::is_valid`.
    pub fn resolve(self, identifier: &str) -> Self {
        match self {
            Self::Autodiscover => {
                if device_id::is_valid(identifier) {
                    Self::DeviceId
                } else {
                    Self::Alias
                }
            }
            other => other,
        }
    }
}

/// Device introspection entry in [`DeviceDetails`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DeviceInterfaceIntrospection {
    pub major: i32,
    pub minor: i32,
    #[serde(default)]
    pub exchanged_messages: u64,
    #[serde(default)]
    pub exchanged_bytes: u64,
}

/// Full device details returned by AppEngine `GET /v1/{realm}/devices/{id}` or `details=true`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DeviceDetails {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub credentials_inhibited: bool,
    #[serde(default)]
    pub last_connection: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_disconnection: Option<DateTime<Utc>>,
    #[serde(default)]
    pub first_registration: Option<DateTime<Utc>>,
    #[serde(default)]
    pub first_credentials_request: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_seen_ip: String,
    #[serde(default)]
    pub last_credentials_request_ip: String,
    #[serde(default)]
    pub total_received_messages: u64,
    #[serde(default)]
    pub total_received_bytes: u64,
    #[serde(default)]
    pub introspection: BTreeMap<String, DeviceInterfaceIntrospection>,
    #[serde(default)]
    pub previous_interfaces: Vec<PreviousInterface>,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

/// Previous interface entry in [`DeviceDetails`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PreviousInterface {
    pub name: String,
    pub major: i32,
    pub minor: i32,
    #[serde(default)]
    pub exchanged_messages: u64,
    #[serde(default)]
    pub exchanged_bytes: u64,
}

/// Fleet statistics returned by `GET /v1/{realm}/stats/devices`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DeviceStats {
    #[serde(default)]
    pub total_devices: u64,
    #[serde(default)]
    pub connected_devices: u64,
}

/// Individual datastream sample returned by AppEngine.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DatastreamIndividualValue {
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub timestamp: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reception_timestamp: Option<DateTime<Utc>>,
}

impl DatastreamIndividualValue {
    /// Returns explicit `timestamp` if present, otherwise `reception_timestamp`.
    pub fn effective_timestamp(&self) -> Option<DateTime<Utc>> {
        self.timestamp.or(self.reception_timestamp)
    }
}

/// Object datastream sample returned by AppEngine (preserves key order).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DatastreamObjectValue {
    #[serde(default)]
    pub timestamp: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub values: IndexMap<String, Value>,
}

/// Sample query ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultSetOrder {
    Ascending,
    Descending,
}

#[derive(Debug, Serialize)]
struct CreateGroupPayload<'a> {
    group_name: &'a str,
    devices: &'a [String],
}

#[derive(Debug, Serialize)]
struct AddDeviceToGroupPayload<'a> {
    device_id: &'a str,
}

impl AstarteClient {
    /// Builds a device-scoped AppEngine URL (`devices/{id}` or `devices-by-alias/{alias}`).
    pub fn appengine_device_url<'a, I>(
        &self,
        realm: &'a str,
        identifier: &'a str,
        id_type: DeviceIdentifierType,
        extra_segments: I,
    ) -> eyre::Result<Url>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let prefix = match id_type.resolve(identifier) {
            DeviceIdentifierType::DeviceId => "devices",
            DeviceIdentifierType::Alias => "devices-by-alias",
            DeviceIdentifierType::Autodiscover => unreachable!(),
        };
        let iter = ["v1", realm, prefix, identifier]
            .into_iter()
            .chain(extra_segments);
        self.service_url(AstarteService::AppEngine, iter)
    }

    /// Fetches one page of device IDs (`GET /v1/{realm}/devices?limit=...&details=false`).
    pub async fn list_devices_id_page(
        &self,
        realm: &str,
        limit: usize,
        from_token: Option<&str>,
    ) -> eyre::Result<(Vec<String>, Option<String>)> {
        let mut url = self.service_url(AstarteService::AppEngine, ["v1", realm, "devices"])?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("limit", &limit.to_string());
            q.append_pair("details", "false");
            if let Some(tok) = from_token {
                q.append_pair("from_token", tok);
            }
        }
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list devices").await?;
        let parsed: PaginatedResponse<Vec<String>> =
            resp.json().await.wrap_err("invalid JSON response")?;
        let next = extract_next_from_token(parsed.links.as_ref().and_then(|l| l.next.as_deref()));
        Ok((parsed.data, next))
    }

    /// Fetches one page of [`DeviceDetails`] (`GET /v1/{realm}/devices?limit=...&details=true`).
    pub async fn list_devices_details_page(
        &self,
        realm: &str,
        limit: usize,
        from_token: Option<&str>,
    ) -> eyre::Result<(Vec<DeviceDetails>, Option<String>)> {
        let mut url = self.service_url(AstarteService::AppEngine, ["v1", realm, "devices"])?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("limit", &limit.to_string());
            q.append_pair("details", "true");
            if let Some(tok) = from_token {
                q.append_pair("from_token", tok);
            }
        }
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list devices").await?;
        let parsed: PaginatedResponse<Vec<DeviceDetails>> =
            resp.json().await.wrap_err("invalid JSON response")?;
        let next = extract_next_from_token(parsed.links.as_ref().and_then(|l| l.next.as_deref()));
        Ok((parsed.data, next))
    }

    /// Gets details for a device by ID or alias.
    pub async fn get_device_details(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
    ) -> eyre::Result<DeviceDetails> {
        let url = self.appengine_device_url(realm, identifier, id_type, [])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp =
            Self::check_status(resp, &[StatusCode::OK], "failed to get device details").await?;
        let parsed: ApiData<DeviceDetails> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data)
    }

    /// Resolves an alias to its canonical Astarte Device ID.
    pub async fn get_device_id_from_alias(&self, realm: &str, alias: &str) -> eyre::Result<String> {
        let details = self
            .get_device_details(realm, alias, DeviceIdentifierType::Alias)
            .await?;
        if details.id.is_empty() {
            return Err(eyre!("empty device ID returned for alias '{alias}'"));
        }
        Ok(details.id)
    }

    // --- Aliases ---

    pub async fn list_device_aliases(
        &self,
        realm: &str,
        device_id: &str,
    ) -> eyre::Result<BTreeMap<String, String>> {
        let details = self
            .get_device_details(realm, device_id, DeviceIdentifierType::DeviceId)
            .await?;
        Ok(details.aliases)
    }

    pub async fn add_device_alias(
        &self,
        realm: &str,
        device_id: &str,
        tag: &str,
        alias: &str,
    ) -> eyre::Result<()> {
        let url =
            self.appengine_device_url(realm, device_id, DeviceIdentifierType::DeviceId, [])?;
        let payload = ApiData::new(serde_json::json!({
            "aliases": {
                tag: alias
            }
        }));
        let req = self.merge_patch_request(url, &payload)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to add device alias",
        )
        .await?;
        Ok(())
    }

    pub async fn delete_device_alias(
        &self,
        realm: &str,
        device_id: &str,
        tag: &str,
    ) -> eyre::Result<()> {
        let url =
            self.appengine_device_url(realm, device_id, DeviceIdentifierType::DeviceId, [])?;
        let payload = ApiData::new(serde_json::json!({
            "aliases": {
                tag: null
            }
        }));
        let req = self.merge_patch_request(url, &payload)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to remove device alias",
        )
        .await?;
        Ok(())
    }

    // --- Attributes ---

    pub async fn list_device_attributes(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
    ) -> eyre::Result<BTreeMap<String, String>> {
        let details = self.get_device_details(realm, identifier, id_type).await?;
        Ok(details.attributes)
    }

    pub async fn set_device_attribute(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        key: &str,
        value: &str,
    ) -> eyre::Result<()> {
        let url = self.appengine_device_url(realm, identifier, id_type, [])?;
        let payload = ApiData::new(serde_json::json!({
            "attributes": {
                key: value
            }
        }));
        let req = self.merge_patch_request(url, &payload)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to set device attribute",
        )
        .await?;
        Ok(())
    }

    pub async fn delete_device_attribute(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        key: &str,
    ) -> eyre::Result<()> {
        let url = self.appengine_device_url(realm, identifier, id_type, [])?;
        let payload = ApiData::new(serde_json::json!({
            "attributes": {
                key: null
            }
        }));
        let req = self.merge_patch_request(url, &payload)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to remove device attribute",
        )
        .await?;
        Ok(())
    }

    // --- Credentials ---

    pub async fn set_device_inhibited(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        inhibit: bool,
    ) -> eyre::Result<()> {
        let url = self.appengine_device_url(realm, identifier, id_type, [])?;
        let payload = ApiData::new(serde_json::json!({
            "credentials_inhibited": inhibit
        }));
        let req = self.merge_patch_request(url, &payload)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to update device credentials inhibition",
        )
        .await?;
        Ok(())
    }

    // --- Stats ---

    pub async fn get_devices_stats(&self, realm: &str) -> eyre::Result<DeviceStats> {
        let url = self.service_url(AstarteService::AppEngine, ["v1", realm, "stats", "devices"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp =
            Self::check_status(resp, &[StatusCode::OK], "failed to get device stats").await?;
        let parsed: ApiData<DeviceStats> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data)
    }

    // --- Groups ---

    pub async fn list_groups(&self, realm: &str) -> eyre::Result<Vec<String>> {
        let url = self.service_url(AstarteService::AppEngine, ["v1", realm, "groups"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list groups").await?;
        let parsed: ApiData<Vec<String>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data)
    }

    pub async fn create_group(
        &self,
        realm: &str,
        group_name: &str,
        devices: &[String],
    ) -> eyre::Result<()> {
        let url = self.service_url(AstarteService::AppEngine, ["v1", realm, "groups"])?;
        let payload = ApiData::new(CreateGroupPayload {
            group_name,
            devices,
        });
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK],
            "failed to create group",
        )
        .await?;
        Ok(())
    }

    pub async fn list_group_devices_page(
        &self,
        realm: &str,
        group_name: &str,
        limit: usize,
        from_token: Option<&str>,
    ) -> eyre::Result<(Vec<String>, Option<String>)> {
        let mut url = self.service_url(
            AstarteService::AppEngine,
            ["v1", realm, "groups", group_name, "devices"],
        )?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("limit", &limit.to_string());
            q.append_pair("details", "false");
            if let Some(tok) = from_token {
                q.append_pair("from_token", tok);
            }
        }
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp =
            Self::check_status(resp, &[StatusCode::OK], "failed to list group devices").await?;
        let parsed: PaginatedResponse<Vec<String>> =
            resp.json().await.wrap_err("invalid JSON response")?;
        let next = extract_next_from_token(parsed.links.as_ref().and_then(|l| l.next.as_deref()));
        Ok((parsed.data, next))
    }

    pub async fn add_device_to_group(
        &self,
        realm: &str,
        group_name: &str,
        device_id: &str,
    ) -> eyre::Result<()> {
        let url = self.service_url(
            AstarteService::AppEngine,
            ["v1", realm, "groups", group_name, "devices"],
        )?;
        let payload = ApiData::new(AddDeviceToGroupPayload { device_id });
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to add device to group",
        )
        .await?;
        Ok(())
    }

    pub async fn remove_device_from_group(
        &self,
        realm: &str,
        group_name: &str,
        device_id: &str,
    ) -> eyre::Result<()> {
        let url = self.service_url(
            AstarteService::AppEngine,
            ["v1", realm, "groups", group_name, "devices", device_id],
        )?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to remove device from group",
        )
        .await?;
        Ok(())
    }

    // --- Snapshots & Samples ---

    /// Fetches raw JSON snapshot for an interface (`GET /v1/{realm}/{device}/interfaces/{iface}`).
    pub async fn get_interface_raw_snapshot(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        interface_name: &str,
    ) -> eyre::Result<Value> {
        let url =
            self.appengine_device_url(realm, identifier, id_type, ["interfaces", interface_name])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(
            resp,
            &[StatusCode::OK],
            "failed to get interface data snapshot",
        )
        .await?;
        let parsed: ApiData<Value> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data)
    }

    /// Fetches one page of datastream samples as raw JSON (`data` field).
    #[allow(clippy::too_many_arguments)]
    pub async fn get_samples_raw(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        interface_name: &str,
        path: &str,
        since: Option<DateTime<Utc>>,
        since_after: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        limit: usize,
    ) -> eyre::Result<Value> {
        let mut extra = vec!["interfaces", interface_name];
        let trimmed_path = path.trim_matches('/');
        let path_parts: Vec<&str> = if trimmed_path.is_empty() {
            Vec::new()
        } else {
            trimmed_path.split('/').collect()
        };
        extra.extend(path_parts);

        let mut url = self.appengine_device_url(realm, identifier, id_type, extra)?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("limit", &limit.to_string());
            q.append_pair("keep_milliseconds", "true");
            if let Some(s) = since {
                q.append_pair("since", &s.to_rfc3339());
            }
            if let Some(sa) = since_after {
                q.append_pair("since_after", &sa.to_rfc3339());
            }
            if let Some(t) = to {
                q.append_pair("to", &t.to_rfc3339());
            }
        }

        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to get samples").await?;
        let parsed: ApiData<Value> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data)
    }

    // --- Sending Data & Properties ---

    /// Publishes datastream data (`POST /v1/{realm}/{device}/interfaces/{iface}/{path}`).
    pub async fn send_datastream(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        interface_name: &str,
        path: &str,
        data: &Value,
    ) -> eyre::Result<()> {
        let mut extra = vec!["interfaces", interface_name];
        let trimmed_path = path.trim_matches('/');
        let parts: Vec<&str> = if trimmed_path.is_empty() {
            Vec::new()
        } else {
            trimmed_path.split('/').collect()
        };
        extra.extend(parts);

        let url = self.appengine_device_url(realm, identifier, id_type, extra)?;
        let payload = ApiData::new(data);
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to publish datastream",
        )
        .await?;
        Ok(())
    }

    /// Sets a server-owned property (`PUT /v1/{realm}/{device}/interfaces/{iface}/{path}`).
    pub async fn set_property(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        interface_name: &str,
        path: &str,
        data: &Value,
    ) -> eyre::Result<()> {
        let mut extra = vec!["interfaces", interface_name];
        let trimmed_path = path.trim_matches('/');
        let parts: Vec<&str> = if trimmed_path.is_empty() {
            Vec::new()
        } else {
            trimmed_path.split('/').collect()
        };
        extra.extend(parts);

        let url = self.appengine_device_url(realm, identifier, id_type, extra)?;
        let payload = ApiData::new(data);
        let req = self.json_request(Method::PUT, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to set property",
        )
        .await?;
        Ok(())
    }

    /// Unsets a server-owned property (`DELETE /v1/{realm}/{device}/interfaces/{iface}/{path}`).
    pub async fn unset_property(
        &self,
        realm: &str,
        identifier: &str,
        id_type: DeviceIdentifierType,
        interface_name: &str,
        path: &str,
    ) -> eyre::Result<()> {
        let mut extra = vec!["interfaces", interface_name];
        let trimmed_path = path.trim_matches('/');
        let parts: Vec<&str> = if trimmed_path.is_empty() {
            Vec::new()
        } else {
            trimmed_path.split('/').collect()
        };
        extra.extend(parts);

        let url = self.appengine_device_url(realm, identifier, id_type, extra)?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::OK, StatusCode::NO_CONTENT],
            "failed to unset property",
        )
        .await?;
        Ok(())
    }
}

/// Extracts `from_token` query parameter from an Astarte `links.next` URL/path.
pub fn extract_next_from_token(next_link: Option<&str>) -> Option<String> {
    let raw = next_link?.trim();
    if raw.is_empty() {
        return None;
    }
    let url = Url::parse(raw)
        .or_else(|_| Url::parse(&format!("http://placeholder.invalid{raw}")))
        .ok()?;
    url.query_pairs()
        .find(|(k, _)| k == "from_token")
        .map(|(_, v)| v.into_owned())
        .filter(|s| !s.is_empty())
}

/// Flattens a nested AppEngine properties JSON tree into `path -> value` pairs.
pub fn flatten_properties_tree(val: &Value, prefix: &str, out: &mut HashMap<String, Value>) {
    if let Value::Object(map) = val {
        for (k, v) in map {
            let next_path = format!("{prefix}/{k}");
            if v.is_object() {
                flatten_properties_tree(v, &next_path, out);
            } else {
                out.insert(next_path, v.clone());
            }
        }
    }
}

/// Flattens a nested AppEngine individual datastream snapshot tree into `path -> DatastreamIndividualValue`.
pub fn flatten_individual_snapshot_tree(
    val: &Value,
    prefix: &str,
    out: &mut HashMap<String, DatastreamIndividualValue>,
) {
    if let Value::Object(map) = val {
        // Leaf datastream object has "value" and "timestamp"/"reception_timestamp"
        if map.contains_key("value")
            && (map.contains_key("timestamp") || map.contains_key("reception_timestamp"))
            && let Ok(parsed) = serde_json::from_value::<DatastreamIndividualValue>(val.clone())
        {
            out.insert(prefix.to_string(), parsed);
            return;
        }
        for (k, v) in map {
            let next_path = format!("{prefix}/{k}");
            flatten_individual_snapshot_tree(v, &next_path, out);
        }
    }
}

/// Flattens a nested AppEngine object datastream snapshot tree into `path -> DatastreamObjectValue`.
pub fn flatten_object_snapshot_tree(
    val: &Value,
    prefix: &str,
    out: &mut HashMap<String, DatastreamObjectValue>,
) {
    if let Value::Object(map) = val {
        if map.contains_key("timestamp")
            && let Ok(parsed) = serde_json::from_value::<DatastreamObjectValue>(val.clone())
        {
            out.insert(prefix.to_string(), parsed);
            return;
        }
        for (k, v) in map {
            let next_path = format!("{prefix}/{k}");
            flatten_object_snapshot_tree(v, &next_path, out);
        }
    }
}
