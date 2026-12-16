//! Kubeconfig parser and read-only Kubernetes REST client using `astarte-device-tls`.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eyre::{Context, eyre};
use reqwest::Url;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use rustls::RootCertStore;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::Deserialize;
use serde_json::Value;

use crate::config::yaml::from_yaml_str;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Kubeconfig {
    #[serde(default)]
    current_context: String,
    #[serde(default)]
    contexts: Vec<NamedContext>,
    #[serde(default)]
    clusters: Vec<NamedCluster>,
    #[serde(default)]
    users: Vec<NamedUser>,
}

#[derive(Debug, Deserialize)]
struct NamedContext {
    name: String,
    context: KubeContext,
}

#[derive(Debug, Default, Deserialize)]
struct KubeContext {
    #[serde(default)]
    cluster: String,
    #[serde(default)]
    user: String,
}

#[derive(Debug, Deserialize)]
struct NamedCluster {
    name: String,
    cluster: KubeCluster,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct KubeCluster {
    #[serde(default)]
    server: String,
    #[serde(default)]
    insecure_skip_tls_verify: bool,
    #[serde(default)]
    certificate_authority: String,
    #[serde(default)]
    certificate_authority_data: String,
}

#[derive(Debug, Deserialize)]
struct NamedUser {
    name: String,
    user: KubeUser,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct KubeUser {
    #[serde(default)]
    token: String,
    #[serde(default, rename = "tokenFile")]
    token_file: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    client_certificate: String,
    #[serde(default)]
    client_certificate_data: String,
    #[serde(default)]
    client_key: String,
    #[serde(default)]
    client_key_data: String,
    #[serde(default)]
    exec: Option<ExecConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecConfig {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: Vec<ExecEnvVar>,
}

#[derive(Debug, Deserialize)]
struct ExecEnvVar {
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
struct ExecCredential {
    #[serde(default)]
    status: Option<ExecCredentialStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecCredentialStatus {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    client_certificate_data: Option<String>,
    #[serde(default)]
    client_key_data: Option<String>,
}

/// Resolves kubeconfig path using `KUBECONFIG` > `--kubeconfig` > `~/.kube/config`.
pub fn resolve_kubeconfig_path(flag: &str) -> eyre::Result<PathBuf> {
    if let Ok(env_kc) = std::env::var("KUBECONFIG")
        && !env_kc.is_empty()
    {
        let first = env_kc.split(':').next().unwrap_or(&env_kc);
        return Ok(PathBuf::from(first));
    }
    if !flag.is_empty() {
        return Ok(PathBuf::from(flag));
    }
    let home = dirs::home_dir().ok_or_else(|| eyre!("cannot determine home directory"))?;
    Ok(home.join(".kube").join("config"))
}

/// Minimal read-only Kubernetes REST client built on `reqwest` and `astarte-device-tls`.
#[derive(Clone)]
pub struct KubeClient {
    server: Url,
    client: reqwest::Client,
}

impl KubeClient {
    /// Constructs a [`KubeClient`] from a kubeconfig file path.
    pub async fn from_kubeconfig(path: &Path) -> eyre::Result<Self> {
        let raw = fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read kubeconfig {}", path.display()))?;
        let kc: Kubeconfig = from_yaml_str(&raw).wrap_err("failed to parse kubeconfig YAML")?;

        let ctx = kc
            .contexts
            .iter()
            .find(|c| c.name == kc.current_context)
            .ok_or_else(|| {
                eyre!(
                    "kubeconfig current-context '{}' not found",
                    kc.current_context
                )
            })?;

        let cluster = kc
            .clusters
            .iter()
            .find(|c| c.name == ctx.context.cluster)
            .ok_or_else(|| eyre!("kubeconfig cluster '{}' not found", ctx.context.cluster))?;

        let user = kc
            .users
            .iter()
            .find(|u| u.name == ctx.context.user)
            .map(|u| &u.user);

        let server = Url::parse(&cluster.cluster.server)
            .wrap_err_with(|| format!("invalid cluster server URL '{}'", cluster.cluster.server))?;

        let mut headers = HeaderMap::new();
        let mut exec_cert_pem: Option<Vec<u8>> = None;
        let mut exec_key_pem: Option<Vec<u8>> = None;

        if let Some(u) = user {
            if !u.token.is_empty() {
                insert_bearer(&mut headers, &u.token)?;
            } else if !u.token_file.is_empty() {
                let tok = fs::read_to_string(&u.token_file)
                    .wrap_err_with(|| format!("failed to read tokenFile {}", u.token_file))?;
                insert_bearer(&mut headers, tok.trim())?;
            } else if !u.username.is_empty() || !u.password.is_empty() {
                let encoded = STANDARD.encode(format!("{}:{}", u.username, u.password));
                let mut val = HeaderValue::from_str(&format!("Basic {encoded}"))?;
                val.set_sensitive(true);
                headers.insert(AUTHORIZATION, val);
            } else if let Some(exec) = &u.exec {
                let cred = run_exec_plugin(exec).await?;
                if let Some(status) = cred.status {
                    if let Some(tok) = status.token.filter(|s| !s.is_empty()) {
                        insert_bearer(&mut headers, &tok)?;
                    }
                    if let Some(cert) = status.client_certificate_data {
                        exec_cert_pem = Some(cert.into_bytes());
                    }
                    if let Some(key) = status.client_key_data {
                        exec_key_pem = Some(key.into_bytes());
                    }
                }
            }
        }

        let client_auth_pem = resolve_client_cert_and_key(path, user, exec_cert_pem, exec_key_pem)?;
        let tls = build_kube_tls_config(path, &cluster.cluster, client_auth_pem)?;

        let client = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()
            .wrap_err("failed to build Kubernetes HTTP client")?;

        Ok(Self { server, client })
    }

    /// Lists Astarte CRs of version `v1alpha3` in `namespace`.
    pub async fn list_astarte_v1alpha3(&self, namespace: &str) -> eyre::Result<Vec<Value>> {
        let mut url = self.server.clone();
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|()| eyre!("invalid Kubernetes server URL"))?;
            segs.pop_if_empty();
            segs.extend([
                "apis",
                "api.astarte-platform.org",
                "v1alpha3",
                "namespaces",
                namespace,
                "astartes",
            ]);
        }

        let resp = self
            .client
            .get(url.clone())
            .send()
            .await
            .wrap_err_with(|| format!("Kubernetes request failed: GET {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(eyre!("Kubernetes API error HTTP {status}: {body}"));
        }

        let list: Value = resp
            .json()
            .await
            .wrap_err("invalid JSON from Kubernetes API")?;
        let items = list
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(items)
    }
}

fn insert_bearer(headers: &mut HeaderMap, token: &str) -> eyre::Result<()> {
    let mut val = HeaderValue::from_str(&format!("Bearer {token}"))?;
    val.set_sensitive(true);
    headers.insert(AUTHORIZATION, val);
    Ok(())
}

async fn run_exec_plugin(exec: &ExecConfig) -> eyre::Result<ExecCredential> {
    let mut cmd = tokio::process::Command::new(&exec.command);
    cmd.args(&exec.args);
    for env_var in &exec.env {
        cmd.env(&env_var.name, &env_var.value);
    }
    let output = cmd
        .output()
        .await
        .wrap_err_with(|| format!("failed to run kubeconfig exec plugin '{}'", exec.command))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(eyre!(
            "kubeconfig exec plugin '{}' failed: {stderr}",
            exec.command
        ));
    }
    serde_json::from_slice(&output.stdout).wrap_err("invalid ExecCredential JSON from exec plugin")
}

fn resolve_data_or_file(
    base_dir: &Path,
    data_b64: &str,
    file_path: &str,
) -> eyre::Result<Option<Vec<u8>>> {
    if !data_b64.is_empty() {
        let bytes = STANDARD
            .decode(data_b64.trim())
            .wrap_err("invalid base64 in kubeconfig")?;
        return Ok(Some(bytes));
    }
    if !file_path.is_empty() {
        let p = Path::new(file_path);
        let resolved = if p.is_absolute() {
            p.to_path_buf()
        } else {
            base_dir.join(p)
        };
        let bytes = fs::read(&resolved)
            .wrap_err_with(|| format!("failed to read {}", resolved.display()))?;
        return Ok(Some(bytes));
    }
    Ok(None)
}

fn resolve_client_cert_and_key(
    kubeconfig_path: &Path,
    user: Option<&KubeUser>,
    exec_cert: Option<Vec<u8>>,
    exec_key: Option<Vec<u8>>,
) -> eyre::Result<Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>> {
    let base_dir = kubeconfig_path.parent().unwrap_or_else(|| Path::new("."));
    let (cert_pem, key_pem) = if let (Some(c), Some(k)) = (exec_cert, exec_key) {
        (c, k)
    } else if let Some(u) = user {
        let Some(c) =
            resolve_data_or_file(base_dir, &u.client_certificate_data, &u.client_certificate)?
        else {
            return Ok(None);
        };
        let Some(k) = resolve_data_or_file(base_dir, &u.client_key_data, &u.client_key)? else {
            return Ok(None);
        };
        (c, k)
    } else {
        return Ok(None);
    };

    let certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut BufReader::new(cert_pem.as_slice()))
            .collect::<Result<Vec<_>, _>>()
            .wrap_err("failed to parse client certificate PEM")?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_pem.as_slice()))
        .wrap_err("failed to parse client private key PEM")?
        .ok_or_else(|| eyre!("no private key found in client key PEM"))?;
    Ok(Some((certs, key)))
}

fn build_kube_tls_config(
    kubeconfig_path: &Path,
    cluster: &KubeCluster,
    client_auth: Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>,
) -> eyre::Result<rustls::ClientConfig> {
    let base_dir = kubeconfig_path.parent().unwrap_or_else(|| Path::new("."));

    if cluster.insecure_skip_tls_verify {
        let builder = astarte_device_tls::insecure::builder()
            .map_err(|e| eyre!("failed to configure insecure TLS: {e}"))?;
        return match client_auth {
            Some((certs, key)) => builder
                .with_client_auth_cert(certs, key)
                .wrap_err("failed to configure client auth"),
            None => Ok(builder.with_no_client_auth()),
        };
    }

    if let Some(ca_pem) = resolve_data_or_file(
        base_dir,
        &cluster.certificate_authority_data,
        &cluster.certificate_authority,
    )? {
        let certs: Vec<CertificateDer<'static>> =
            rustls_pemfile::certs(&mut BufReader::new(ca_pem.as_slice()))
                .collect::<Result<Vec<_>, _>>()
                .wrap_err("failed to parse cluster certificate authority PEM")?;
        let mut store = RootCertStore::empty();
        store.add_parsable_certificates(certs);

        let provider = CryptoProvider::get_default().map_or_else(
            || Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
            Arc::clone,
        );
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| eyre!("TLS protocol error: {e}"))?
            .with_root_certificates(store);

        return match client_auth {
            Some((certs, key)) => builder
                .with_client_auth_cert(certs, key)
                .wrap_err("failed to configure client auth"),
            None => Ok(builder.with_no_client_auth()),
        };
    }

    let builder = astarte_device_tls::builder()
        .map_err(|e| eyre!("failed to configure TLS via astarte-device-tls: {e}"))?;
    match client_auth {
        Some((certs, key)) => builder
            .with_client_auth_cert(certs, key)
            .wrap_err("failed to configure client auth"),
        None => Ok(builder.with_no_client_auth()),
    }
}
