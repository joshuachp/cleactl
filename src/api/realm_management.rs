//! Realm Management REST API client methods (interfaces, triggers, trigger delivery policies).

use eyre::Context;
use reqwest::{Method, StatusCode};
use serde_json::Value;

use super::auth::AstarteService;
use super::{ApiData, AstarteClient};
use crate::models::trigger::AstarteTrigger;

impl AstarteClient {
    // --- Interfaces ---

    /// Lists all interface names installed in `realm`.
    pub async fn list_interfaces(&self, realm: &str) -> eyre::Result<Vec<String>> {
        let url = self.service_url(AstarteService::RealmManagement, ["v1", realm, "interfaces"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list interfaces").await?;
        let body: ApiData<Vec<String>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Lists major versions of an interface.
    pub async fn list_interface_major_versions(
        &self,
        realm: &str,
        interface_name: &str,
    ) -> eyre::Result<Vec<i32>> {
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "interfaces", interface_name],
        )?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(
            resp,
            &[StatusCode::OK],
            "failed to list interface major versions",
        )
        .await?;
        let body: ApiData<Vec<i32>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Retrieves an interface JSON definition by name and major version.
    pub async fn get_interface_json(
        &self,
        realm: &str,
        interface_name: &str,
        major: i32,
    ) -> eyre::Result<Value> {
        let major_str = major.to_string();
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "interfaces", interface_name, &major_str],
        )?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to get interface").await?;
        let body: ApiData<Value> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Installs a new interface synchronously (`?async_operation=false`).
    pub async fn install_interface(&self, realm: &str, interface_json: &Value) -> eyre::Result<()> {
        let mut url =
            self.service_url(AstarteService::RealmManagement, ["v1", realm, "interfaces"])?;
        url.query_pairs_mut()
            .append_pair("async_operation", "false");
        let payload = ApiData::new(interface_json);
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK],
            "failed to install interface",
        )
        .await?;
        Ok(())
    }

    /// Updates an existing interface synchronously (`?async_operation=false`).
    pub async fn update_interface(
        &self,
        realm: &str,
        interface_name: &str,
        major: i32,
        interface_json: &Value,
    ) -> eyre::Result<()> {
        let major_str = major.to_string();
        let mut url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "interfaces", interface_name, &major_str],
        )?;
        url.query_pairs_mut()
            .append_pair("async_operation", "false");
        let payload = ApiData::new(interface_json);
        let req = self.json_request(Method::PUT, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to update interface",
        )
        .await?;
        Ok(())
    }

    /// Deletes a draft interface (`DELETE /v1/{realm}/interfaces/{name}/{major}`).
    pub async fn delete_interface(
        &self,
        realm: &str,
        interface_name: &str,
        major: i32,
    ) -> eyre::Result<()> {
        let major_str = major.to_string();
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "interfaces", interface_name, &major_str],
        )?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to delete interface",
        )
        .await?;
        Ok(())
    }

    // --- Triggers ---

    /// Lists all triggers in `realm`.
    pub async fn list_triggers(&self, realm: &str) -> eyre::Result<Vec<String>> {
        let url = self.service_url(AstarteService::RealmManagement, ["v1", realm, "triggers"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to list triggers").await?;
        let body: ApiData<Vec<String>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Gets a trigger definition by name.
    pub async fn get_trigger(
        &self,
        realm: &str,
        trigger_name: &str,
    ) -> eyre::Result<AstarteTrigger> {
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "triggers", trigger_name],
        )?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(resp, &[StatusCode::OK], "failed to get trigger").await?;
        let body: ApiData<AstarteTrigger> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Installs a trigger (`POST /v1/{realm}/triggers`).
    pub async fn install_trigger(&self, realm: &str, trigger: &AstarteTrigger) -> eyre::Result<()> {
        let url = self.service_url(AstarteService::RealmManagement, ["v1", realm, "triggers"])?;
        let payload = ApiData::new(trigger);
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK],
            "failed to install trigger",
        )
        .await?;
        Ok(())
    }

    /// Deletes a trigger by name (`DELETE /v1/{realm}/triggers/{name}`).
    pub async fn delete_trigger(&self, realm: &str, trigger_name: &str) -> eyre::Result<()> {
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "triggers", trigger_name],
        )?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to delete trigger",
        )
        .await?;
        Ok(())
    }

    // --- Trigger Delivery Policies ---

    /// Lists all trigger delivery policies (`GET /v1/{realm}/policies`).
    pub async fn list_trigger_policies(&self, realm: &str) -> eyre::Result<Vec<String>> {
        let url = self.service_url(AstarteService::RealmManagement, ["v1", realm, "policies"])?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(
            resp,
            &[StatusCode::OK],
            "failed to list trigger delivery policies",
        )
        .await?;
        let body: ApiData<Vec<String>> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Gets a trigger delivery policy (`GET /v1/{realm}/policies/{name}`).
    pub async fn get_trigger_policy(&self, realm: &str, policy_name: &str) -> eyre::Result<Value> {
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "policies", policy_name],
        )?;
        let req = self.json_request::<()>(Method::GET, url, None)?;
        let resp = self.send(req).await?;
        let resp = Self::check_status(
            resp,
            &[StatusCode::OK],
            "failed to get trigger delivery policy",
        )
        .await?;
        let body: ApiData<Value> = resp.json().await.wrap_err("invalid JSON response")?;
        Ok(body.data)
    }

    /// Installs a trigger delivery policy (`POST /v1/{realm}/policies`).
    pub async fn install_trigger_policy(&self, realm: &str, policy: &Value) -> eyre::Result<()> {
        let url = self.service_url(AstarteService::RealmManagement, ["v1", realm, "policies"])?;
        let payload = ApiData::new(policy);
        let req = self.json_request(Method::POST, url, Some(&payload))?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::CREATED, StatusCode::OK],
            "failed to install trigger delivery policy",
        )
        .await?;
        Ok(())
    }

    /// Deletes a trigger delivery policy (`DELETE /v1/{realm}/policies/{name}`).
    pub async fn delete_trigger_policy(&self, realm: &str, policy_name: &str) -> eyre::Result<()> {
        let url = self.service_url(
            AstarteService::RealmManagement,
            ["v1", realm, "policies", policy_name],
        )?;
        let req = self.json_request::<()>(Method::DELETE, url, None)?;
        let resp = self.send(req).await?;
        Self::check_status(
            resp,
            &[StatusCode::NO_CONTENT, StatusCode::OK],
            "failed to delete trigger delivery policy",
        )
        .await?;
        Ok(())
    }
}
