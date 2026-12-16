//! Root CLI definition, global flags, completion generation, and command dispatch.

pub mod appengine;
pub mod cluster;
pub mod config_cmd;
pub mod external;
pub mod housekeeping;
pub mod pairing;
pub mod realm;
pub mod utils_cmd;

use std::ffi::OsString;

use clap::{Parser, Subcommand};

use crate::config::GlobalOverrides;

use self::appengine::{AppEngineCmd, handle_appengine};
use self::cluster::{ClusterCmd, handle_cluster};
use self::config_cmd::{ConfigCmd, handle_config};
use self::external::handle_external;
use self::housekeeping::{HousekeepingCmd, handle_housekeeping};
use self::pairing::{PairingCmd, handle_pairing};
use self::realm::{RealmManagementCmd, handle_realm_management};
use self::utils_cmd::{UtilsCmd, handle_utils};

#[derive(Debug, Parser)]
#[command(
    name = env!("CARGO_PKG_NAME"),
    long_about = env!("CARGO_PKG_DESCRIPTION"),
    version,
)]
pub struct Cli {
    /// Config directory (default is platform config dir / astarte)
    #[arg(long = "config-dir", global = true)]
    pub config_dir: Option<String>,
    /// Configuration context to use. When not specified, defaults to current context.
    #[arg(long = "context", global = true)]
    pub context: Option<String>,
    /// Base url for your Astarte deployment (e.g. https://api.astarte.example.com)
    #[arg(short = 'u', long = "astarte-url", global = true)]
    pub astarte_url: Option<String>,
    /// Token for authenticating against Astarte APIs
    #[arg(short = 't', long = "token", global = true)]
    pub token: Option<String>,
    /// When set, ignore SSL errors towards the Astarte APIs
    #[arg(long = "ignore-ssl-errors", global = true, default_value_t = false)]
    pub ignore_ssl_errors: bool,

    #[command(subcommand)]
    pub command: RootSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum RootSubcommand {
    /// Interact with AppEngine API
    Appengine(AppEngineCmd),
    /// Interact with a remote Astarte Cluster
    Cluster(ClusterCmd),
    /// Manage local astartectl configuration
    Config(ConfigCmd),
    /// Interact with Housekeeping API
    Housekeeping(HousekeepingCmd),
    /// Interact with Pairing API
    Pairing(PairingCmd),
    /// Interact with Realm Management API
    RealmManagement(RealmManagementCmd),
    /// Various utilities to interact with Astarte
    Utils(UtilsCmd),
    /// Show cleactl version
    Version,
    /// Execute an external git-style subcommand (`cleactl-<name>` in `$PATH`)
    #[command(external_subcommand)]
    External(Vec<OsString>),
}

impl Cli {
    pub fn global_overrides(&self) -> GlobalOverrides {
        GlobalOverrides {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            astarte_url: self.astarte_url.clone(),
            token: self.token.clone(),
            ignore_ssl_errors: self.ignore_ssl_errors,
        }
    }
}

/// Runs the parsed CLI command.
pub async fn run(cli: Cli) -> eyre::Result<()> {
    let globals = cli.global_overrides();
    match cli.command {
        RootSubcommand::Appengine(c) => handle_appengine(c, &globals).await,
        RootSubcommand::Cluster(c) => handle_cluster(c).await,
        RootSubcommand::Config(c) => handle_config(c, &globals),
        RootSubcommand::Housekeeping(c) => handle_housekeeping(c, &globals).await,
        RootSubcommand::Pairing(c) => handle_pairing(c, &globals).await,
        RootSubcommand::RealmManagement(c) => handle_realm_management(c, &globals).await,
        RootSubcommand::Utils(c) => handle_utils(c, &globals),
        RootSubcommand::Version => {
            println!("cleactl {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        RootSubcommand::External(args) => handle_external(args, &globals).await,
    }
}
