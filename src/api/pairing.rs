//! Pairing Agent REST API client methods.

use eyre::Context;
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};

use super::auth::AstarteService;
use super::{ApiData, AstarteClient};

#[derive(Debug, Serialize)]
struct RegisterDevicePayload<'a> {
    hw_id: &'a str,
}

#[derive(Debug, Deserialize)]
struct RegisterDeviceResponse {
    credentials_secret: String,
}

impl AstarteClient {
    /// Registers a device via the Pairing Agent API (`POST /v1/{realm}/agent/devices`).
    pub async fn register_device(&self, realm: &str, device_id: &str) -> eyre::Result<String> {
        let url = self.service_url(AstarteService::Pairing, ["v1", realm, "agent", "devices"])?;
        let payload = ApiData::new(RegisterDevicePayload { hw_id: device_id });
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        let resp =
            Self::check_status(resp, &[StatusCode::CREATED], "failed to register device").await?;
        let parsed: ApiData<RegisterDeviceResponse> =
            resp.json().await.wrap_err("invalid JSON response")?;
        Ok(parsed.data.credentials_secret)
    }

    /// Unregisters a device via the Pairing Agent API (`DELETE /v1/{realm}/agent/devices/{device_id}`).
    pub async fn unregister_device(&self, realm: &str, device_id: &str) -> eyre::Result<()> {
        let url = self.service_url(
            AstarteService::Pairing,
            ["v1", realm, "agent", "devices", device_id],
        )?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to unregister device",
        )
        .await?;
        Ok(())
    }
}
