//! Astarte HTTP API client modeled on `astarte-device-sdk-rust` pairing client with
//! TLS initialized via `astarte-device-tls`.

pub mod appengine;
pub mod auth;
pub mod housekeeping;
pub mod pairing;
pub mod realm_management;

use std::str::FromStr;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eyre::{Context, eyre};
use http::header::CONTENT_TYPE;
use http_body_util::{BodyExt, Limited};
use mime::{APPLICATION_JSON, Mime};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Method, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tracing::{debug, error, trace};

use self::auth::{AstarteService, generate_full_access_jwt};

/// Generic Astarte API `{"data": ...}` envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiData<T> {
    pub data: T,
}

impl<T> ApiData<T> {
    pub fn new(data: T) -> Self {
        Self { data }
    }
}

/// Pagination links returned by Astarte AppEngine list endpoints.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PageLinks {
    #[serde(rename = "self", default)]
    pub current: Option<String>,
    #[serde(default)]
    pub next: Option<String>,
}

/// Paginated Astarte API response envelope.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PaginatedResponse<T> {
    pub data: T,
    #[serde(default)]
    pub links: Option<PageLinks>,
}

/// Service URL configuration matching `astartectl`'s precedence rules.
#[derive(Debug, Clone, Default)]
pub struct ServiceUrls {
    pub housekeeping: Option<Url>,
    pub realm_management: Option<Url>,
    pub pairing: Option<Url>,
    pub appengine: Option<Url>,
}

impl ServiceUrls {
    /// Builds [`ServiceUrls`] from either individual URLs or a base Astarte URL.
    ///
    /// If any individual URL is non-empty, ONLY individual URLs are used (matching `astartectl`).
    pub fn from_config(
        base_url: &str,
        housekeeping: &str,
        realm_management: &str,
        pairing: &str,
        appengine: &str,
    ) -> eyre::Result<Self> {
        let any_individual = !housekeeping.is_empty()
            || !realm_management.is_empty()
            || !pairing.is_empty()
            || !appengine.is_empty();

        if any_individual {
            return Ok(Self {
                housekeeping: parse_opt_url(housekeeping)?,
                realm_management: parse_opt_url(realm_management)?,
                pairing: parse_opt_url(pairing)?,
                appengine: parse_opt_url(appengine)?,
            });
        }

        if base_url.is_empty() {
            return Err(eyre!(
                "either astarte-url or an individual API URL have to be specified"
            ));
        }

        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            housekeeping: Some(Url::parse(&format!("{trimmed}/housekeeping"))?),
            realm_management: Some(Url::parse(&format!("{trimmed}/realmmanagement"))?),
            pairing: Some(Url::parse(&format!("{trimmed}/pairing"))?),
            appengine: Some(Url::parse(&format!("{trimmed}/appengine"))?),
        })
    }

    pub fn url_for(&self, service: AstarteService) -> eyre::Result<&Url> {
        match service {
            AstarteService::Housekeeping => self
                .housekeeping
                .as_ref()
                .ok_or_else(|| eyre!("Housekeeping API URL is not configured")),
            AstarteService::RealmManagement => self
                .realm_management
                .as_ref()
                .ok_or_else(|| eyre!("Realm Management API URL is not configured")),
            AstarteService::Pairing => self
                .pairing
                .as_ref()
                .ok_or_else(|| eyre!("Pairing API URL is not configured")),
            AstarteService::AppEngine => self
                .appengine
                .as_ref()
                .ok_or_else(|| eyre!("AppEngine API URL is not configured")),
            _ => Err(eyre!("no REST base URL for service {}", service.as_str())),
        }
    }
}

fn parse_opt_url(raw: &str) -> eyre::Result<Option<Url>> {
    if raw.is_empty() {
        Ok(None)
    } else {
        Ok(Some(
            Url::parse(raw).wrap_err_with(|| format!("invalid URL '{raw}'"))?,
        ))
    }
}

/// Resolves an authentication JWT token from explicit `--token`, key file, base64 key, or stored token.
pub fn resolve_auth_token(
    explicit_token: &str,
    key_file: &str,
    key_b64: &str,
    stored_token: &str,
    key_flag_label: &str,
) -> eyre::Result<String> {
    if !explicit_token.is_empty() {
        return Ok(explicit_token.to_string());
    }
    if !key_file.is_empty() {
        let pem_bytes = std::fs::read(key_file)
            .wrap_err_with(|| format!("failed to read private key file '{key_file}'"))?;
        return generate_full_access_jwt(&pem_bytes, 60);
    }
    if !key_b64.is_empty() {
        let pem_bytes = STANDARD
            .decode(key_b64.trim())
            .wrap_err("failed to base64-decode private key from config")?;
        return generate_full_access_jwt(&pem_bytes, 60);
    }
    if !stored_token.is_empty() {
        return Ok(stored_token.to_string());
    }
    Err(eyre!("{key_flag_label} or token is required"))
}

/// Prepared HTTP request supporting both execution and `--to-curl` rendering.
#[derive(Debug, Clone)]
pub struct AstarteRequest {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<String>,
}

impl AstarteRequest {
    /// Formats this request as an executable `curl` command, matching `astarte-go`'s `ToCurl()`.
    pub fn to_curl(&self, auth_token: &str) -> String {
        let mut parts = vec![
            "curl".to_string(),
            "-X".to_string(),
            self.method.to_string(),
        ];

        parts.push("-H".to_string());
        parts.push(shell_quote(&format!("Authorization: Bearer {auth_token}")));

        for (name, value) in &self.headers {
            if let Ok(v) = value.to_str() {
                parts.push("-H".to_string());
                parts.push(shell_quote(&format!("{name}: {v}")));
            }
        }

        if let Some(body) = &self.body {
            if !self.headers.contains_key(CONTENT_TYPE) {
                parts.push("-H".to_string());
                parts.push("'Content-Type: application/json'".to_string());
            }
            parts.push("-d".to_string());
            parts.push(shell_quote(body));
        }

        parts.push(shell_quote(self.url.as_str()));
        parts.join(" ")
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Error returned when `--to-curl` printed the curl command and the handler should exit cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurlPrintedError;

impl std::fmt::Display for CurlPrintedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("curl printed")
    }
}

impl std::error::Error for CurlPrintedError {}

/// Shared Astarte REST client initialized with `astarte-device-tls`.
#[derive(Clone)]
pub struct AstarteClient {
    urls: ServiceUrls,
    token: String,
    client: reqwest::Client,
    to_curl: bool,
}

impl AstarteClient {
    /// Creates an [`AstarteClient`] using `astarte-device-tls` for TLS configuration.
    pub fn new(
        urls: ServiceUrls,
        token: impl Into<String>,
        ignore_ssl_errors: bool,
        to_curl: bool,
    ) -> eyre::Result<Self> {
        let token = token.into();
        let mut headers = HeaderMap::new();
        let auth = format!("Bearer {token}");
        let mut value =
            HeaderValue::from_str(&auth).wrap_err("invalid authorization token header")?;
        value.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, value);

        let tls: rustls::ClientConfig = if ignore_ssl_errors {
            astarte_device_tls::insecure::insecure()
                .map_err(|e| eyre!("couldn't configure insecure TLS: {e}"))?
        } else {
            astarte_device_tls::config().map_err(|e| eyre!("couldn't configure TLS: {e}"))?
        };

        let client = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()
            .wrap_err("failed to build HTTP client")?;

        Ok(Self {
            urls,
            token,
            client,
            to_curl,
        })
    }

    pub fn urls(&self) -> &ServiceUrls {
        &self.urls
    }

    pub fn to_curl_enabled(&self) -> bool {
        self.to_curl
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Builds a URL for `service` by safely appending `segments` as individual path segments.
    ///
    /// Using `path_segments_mut().extend(...)` guarantees that `/` or spaces inside a segment
    /// (such as group names or aliases) are properly percent-encoded.
    pub fn service_url<'a, I>(&self, service: AstarteService, segments: I) -> eyre::Result<Url>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let base = self.urls.url_for(service)?;
        let mut url = base.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| eyre!("base URL '{}' cannot be a base", base))?;
            // Strip any trailing empty segment from a trailing slash on base URL
            path.pop_if_empty();
            path.extend(segments);
        }
        debug!(%url);
        Ok(url)
    }

    /// Builds an [`AstarteRequest`] with optional JSON body.
    pub fn json_request<B: Serialize>(
        &self,
        method: Method,
        url: Url,
        body: Option<&B>,
    ) -> eyre::Result<AstarteRequest> {
        let mut headers = HeaderMap::new();
        let body_str = match body {
            Some(b) => {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                Some(serde_json::to_string(b).wrap_err("failed to serialize request body")?)
            }
            None => None,
        };
        Ok(AstarteRequest {
            method,
            url,
            headers,
            body: body_str,
        })
    }

    /// Builds an [`AstarteRequest`] with `Content-Type: application/merge-patch+json`.
    pub fn merge_patch_request<B: Serialize>(
        &self,
        url: Url,
        body: &B,
    ) -> eyre::Result<AstarteRequest> {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/merge-patch+json"),
        );
        let body_str = serde_json::to_string(body).wrap_err("failed to serialize patch body")?;
        Ok(AstarteRequest {
            method: Method::PATCH,
            url,
            headers,
            body: Some(body_str),
        })
    }

    /// Prints curl and exits early (via [`CurlPrintedError`]) if `--to-curl` is active,
    /// otherwise sends the request and returns the HTTP [`Response`].
    pub async fn send(&self, req: AstarteRequest) -> eyre::Result<Response> {
        if self.to_curl {
            println!("{}", req.to_curl(&self.token));
            return Err(CurlPrintedError.into());
        }

        let mut builder = self.client.request(req.method.clone(), req.url.clone());
        builder = builder.headers(req.headers.clone());
        if let Some(body) = req.body {
            builder = builder.body(body);
        }

        let resp = builder
            .send()
            .await
            .wrap_err_with(|| format!("HTTP request failed: {} {}", req.method, req.url))?;
        Ok(resp)
    }

    /// Checks whether `resp.status()` is in `expected`; otherwise reads error JSON and returns Err.
    pub async fn check_status(
        resp: Response,
        expected: &[StatusCode],
        context: &str,
    ) -> eyre::Result<Response> {
        let status = resp.status();
        if expected.contains(&status) {
            return Ok(resp);
        }
        let detail = read_error_body(resp).await;
        match detail {
            Some(msg) => Err(eyre!("{context}: HTTP {status}: {msg}")),
            None => Err(eyre!("{context}: HTTP {status}")),
        }
    }
}

/// Reads an HTTP error response body (up to 64 KiB) following the pattern in
/// `astarte-device-sdk-rust/src/transport/mqtt/pairing/client.rs`.
async fn read_error_body(resp: Response) -> Option<String> {
    const LIMIT: usize = 64 * 1024;

    let is_json = resp.headers().get(CONTENT_TYPE).is_some_and(|value| {
        let Ok(value) = value.to_str() else {
            trace!("invalid content-type header");
            return false;
        };
        match Mime::from_str(value) {
            Ok(mime) => mime.essence_str() == APPLICATION_JSON,
            Err(error) => {
                error!(%error, "couldn't parse mime");
                false
            }
        }
    });

    let body = http::Response::<reqwest::Body>::from(resp).into_body();
    let collected = match Limited::new(body, LIMIT).collect().await {
        Ok(b) => b.to_bytes(),
        Err(error) => {
            error!(%error, "couldn't read HTTP error response body");
            return None;
        }
    };

    if collected.is_empty() {
        return None;
    }

    if is_json && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&collected) {
        return Some(val.to_string());
    }

    Some(String::from_utf8_lossy(&collected).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_service_urls_precedence() {
        let urls =
            ServiceUrls::from_config("https://api.astarte.example.com/", "", "", "", "").unwrap();
        assert_eq!(
            urls.appengine.as_ref().unwrap().as_str(),
            "https://api.astarte.example.com/appengine"
        );
        assert_eq!(
            urls.realm_management.as_ref().unwrap().as_str(),
            "https://api.astarte.example.com/realmmanagement"
        );

        let ind = ServiceUrls::from_config(
            "https://api.astarte.example.com",
            "",
            "",
            "",
            "https://custom-app.example.com",
        )
        .unwrap();
        assert_eq!(
            ind.appengine.as_ref().unwrap().as_str(),
            "https://custom-app.example.com/"
        );
        assert!(ind.realm_management.is_none());
    }
}
