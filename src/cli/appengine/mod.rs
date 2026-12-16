//! `cleactl appengine` subcommands (`devices`, `groups`, `stats`).

pub mod devices;
pub mod groups;

use clap::{Args, Subcommand};
use eyre::eyre;

use crate::api::auth::{AstarteService, is_jwt_valid_for_service};
use crate::api::{AstarteClient, CurlPrintedError, ServiceUrls, resolve_auth_token};
use crate::config::{GlobalOverrides, ResolvedConfig};

use self::devices::{DevicesCmd, handle_devices};
use self::groups::{GroupsCmd, handle_groups};

#[derive(Debug, Args)]
#[command(about = "Interact with AppEngine API")]
pub struct AppEngineCmd {
    /// Path to realm private key to generate JWT for authentication
    #[arg(short = 'k', long = "realm-key", global = true, default_value = "")]
    pub realm_key: String,
    /// AppEngine API base URL
    #[arg(long = "appengine-url", global = true, default_value = "")]
    pub appengine_url: String,
    /// Realm Management API base URL
    #[arg(long = "realm-management-url", global = true, default_value = "")]
    pub realm_management_url: String,
    /// The name of the realm that will be queried
    #[arg(short = 'r', long = "realm-name", global = true, default_value = "")]
    pub realm_name: String,
    /// When set, prints a curl command instead of running the HTTP request
    #[arg(long = "to-curl", global = true, default_value_t = false)]
    pub to_curl: bool,
    #[command(subcommand)]
    pub command: AppEngineSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum AppEngineSubcommand {
    /// Manage devices
    #[command(alias = "device")]
    Devices(DevicesCmd),
    /// Manage groups
    #[command(alias = "group")]
    Groups(GroupsCmd),
    /// Show statistics
    #[command(visible_aliases = ["stat", "statistics"])]
    Stats(StatsCmd),
}

#[derive(Debug, Args)]
pub struct StatsCmd {
    #[command(subcommand)]
    pub command: StatsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum StatsSubcommand {
    /// Show device statistics
    #[command(alias = "device")]
    Devices,
}

pub async fn handle_appengine(cmd: AppEngineCmd, globals: &GlobalOverrides) -> eyre::Result<()> {
    let mut cfg = ResolvedConfig::load(globals);
    if !cmd.realm_key.is_empty() {
        cfg.realm_key_file = cmd.realm_key.clone();
    }
    if !cmd.appengine_url.is_empty() {
        cfg.individual_urls.appengine = cmd.appengine_url.clone();
    }
    if !cmd.realm_management_url.is_empty() {
        cfg.individual_urls.realm_management = cmd.realm_management_url.clone();
    }
    if !cmd.realm_name.is_empty() {
        cfg.realm.name = cmd.realm_name.clone();
    }

    if cfg.individual_urls.appengine.is_empty() && !cfg.individual_urls.realm_management.is_empty()
    {
        return Err(eyre!(
            "either astarte-url or appengine-url have to be specified"
        ));
    }

    if cfg.realm.name.is_empty() {
        return Err(eyre!("realm is required"));
    }

    let token = resolve_auth_token(
        &cfg.token,
        &cfg.realm_key_file,
        &cfg.realm.key,
        &cfg.realm.token,
        "realm-key-file",
    )?;
    let urls = ServiceUrls::from_config(
        &cfg.url,
        "",
        &cfg.individual_urls.realm_management,
        "",
        &cfg.individual_urls.appengine,
    )?;
    let client = AstarteClient::new(urls, token, cfg.ignore_ssl_errors, cmd.to_curl)?;
    let realm = &cfg.realm.name;
    let explicit_token_passed = globals.token.as_deref().is_some_and(|t| !t.is_empty());

    let res = match cmd.command {
        AppEngineSubcommand::Devices(d) => {
            handle_devices(d, &client, realm, explicit_token_passed).await
        }
        AppEngineSubcommand::Groups(g) => handle_groups(g, &client, realm).await,
        AppEngineSubcommand::Stats(s) => match s.command {
            StatsSubcommand::Devices => {
                let stats = client.get_devices_stats(realm).await?;
                println!(
                    "{{TotalDevices:{} ConnectedDevices:{}}}",
                    stats.total_devices, stats.connected_devices
                );
                Ok(())
            }
        },
    };

    if let Err(err) = res {
        if err.downcast_ref::<CurlPrintedError>().is_some() {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

/// Determines whether Realm Management interface checks should be skipped.
pub(crate) fn should_skip_realm_management_checks(
    client: &AstarteClient,
    skip_flag: bool,
    explicit_token_passed: bool,
) -> bool {
    if skip_flag || client.urls().realm_management.is_none() {
        return true;
    }
    if explicit_token_passed
        && let Ok(valid) = is_jwt_valid_for_service(client.token(), AstarteService::RealmManagement)
        && !valid
    {
        println!(
            "Warning: provided token does not allow for RealmManagement checks. This might lead to unexpected errors."
        );
        return true;
    }
    false
}
