//! Housekeeping REST API client methods.

use std::collections::BTreeMap;

use eyre::Context;
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::AstarteService;
use super::{ApiData, AstarteClient};

/// Options for creating a realm via Housekeeping API.
#[derive(Debug, Clone, Serialize)]
pub struct CreateRealmRequest {
    pub realm_name: String,
    pub jwt_public_key_pem: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replication_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replication_factor: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub datacenter_replication_factors: Option<BTreeMap<String, i64>>,
}

/// Realm details returned by `GET /v1/realms/{realm}`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RealmDetails {
    pub realm_name: String,
    #[serde(default)]
    pub jwt_public_key_pem: String,
    #[serde(default)]
    pub replication_class: String,
    #[serde(default)]
    pub replication_factor: Option<i64>,
    #[serde(default)]
    pub datacenter_replication_factors: Option<BTreeMap<String, i64>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl AstarteClient {
    /// Lists all realms (`GET /v1/realms`).
    pub async fn list_realms(&self) -> eyre::Result<Vec<String>> {
        let url = self.service_url(AstarteService::Housekeeping, ["v1", "realms"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list realms").await?;
        let body: ApiData<Vec<String>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Gets details for a single realm (`GET /v1/realms/{realm}`).
    pub async fn get_realm(&self, realm: &str) -> eyre::Result<RealmDetails> {
        let url = self.service_url(AstarteService::Housekeeping, ["v1", "realms", realm])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to get realm").await?;
        let body: ApiData<RealmDetails> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Creates a new realm (`POST /v1/realms`).
    pub async fn create_realm(&self, payload: CreateRealmRequest) -> eyre::Result<()> {
        let url = self.service_url(AstarteService::Housekeeping, ["v1", "realms"])?;
        let body = ApiData::new(payload);
        let req = self.json_request(Method::POST, url, Some(&body))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK],
            "failed to create realm",
        )
        .await?;
        Ok(())
    }
}
