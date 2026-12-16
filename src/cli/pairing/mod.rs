//! `cleactl pairing` subcommands (`agent register|unregister`).

use clap::{Args, Subcommand};
use eyre::eyre;

use crate::api::{AstarteClient, CurlPrintedError, ServiceUrls, resolve_auth_token};
use crate::config::{GlobalOverrides, ResolvedConfig};
use crate::models::device_id;
use crate::output::prompt::ask_for_confirmation;

#[derive(Debug, Args)]
#[command(about = "Interact with Pairing API")]
pub struct PairingCmd {
    /// Path to realm private key to generate JWT for authentication
    #[arg(short = 'k', long = "realm-key", global = true, default_value = "")]
    pub realm_key: String,
    /// Pairing API base URL
    #[arg(long = "pairing-url", global = true, default_value = "")]
    pub pairing_url: String,
    /// The name of the realm that will be queried
    #[arg(short = 'r', long = "realm-name", global = true, default_value = "")]
    pub realm_name: String,
    /// When set, prints a curl command instead of running the HTTP request
    #[arg(long = "to-curl", global = true, default_value_t = false)]
    pub to_curl: bool,
    #[command(subcommand)]
    pub command: PairingSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum PairingSubcommand {
    /// Manage devices via Pairing Agent API
    Agent(AgentCmd),
}

#[derive(Debug, Args)]
pub struct AgentCmd {
    #[command(subcommand)]
    pub command: AgentSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum AgentSubcommand {
    /// Register a new device
    Register {
        device_id: String,
        /// Output only the credentials secret
        #[arg(long = "compact-output", default_value_t = false)]
        compact_output: bool,
    },
    /// Unregister a device
    Unregister {
        device_id: String,
        /// Non-interactive mode, answer yes to confirmation prompts
        #[arg(short = 'y', long = "non-interactive", default_value_t = false)]
        non_interactive: bool,
    },
}

pub async fn handle_pairing(cmd: PairingCmd, globals: &GlobalOverrides) -> eyre::Result<()> {
    let mut cfg = ResolvedConfig::load(globals);
    if !cmd.realm_key.is_empty() {
        cfg.realm_key_file = cmd.realm_key.clone();
    }
    if !cmd.pairing_url.is_empty() {
        cfg.individual_urls.pairing = cmd.pairing_url.clone();
    }
    if !cmd.realm_name.is_empty() {
        cfg.realm.name = cmd.realm_name.clone();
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
    let urls = ServiceUrls::from_config(&cfg.url, "", "", &cfg.individual_urls.pairing, "")?;
    let client = AstarteClient::new(urls, token, cfg.ignore_ssl_errors, cmd.to_curl)?;

    let res: eyre::Result<()> = match cmd.command {
        PairingSubcommand::Agent(agent) => match agent.command {
            AgentSubcommand::Register {
                device_id: id,
                compact_output,
            } => {
                if !device_id::is_valid(&id) {
                    return Err(eyre!("invalid device id"));
                }
                let secret = client.register_device(&cfg.realm.name, &id).await?;
                if compact_output {
                    println!("{secret}");
                } else {
                    println!(
                        "Device {id} successfully registered in Realm {}.",
                        cfg.realm.name
                    );
                    println!("The Device's Credentials Secret is \"{secret}\".\n");
                    println!(
                        "Please don't share the Credentials Secret, and ensure it is transferred securely to your Device."
                    );
                    println!(
                        "Once the Device pairs for the first time, the Credentials Secret will be associated permanently to the Device and it won't be changeable anymore."
                    );
                }
                Ok(())
            }
            AgentSubcommand::Unregister {
                device_id: id,
                non_interactive,
            } => {
                if !device_id::is_valid(&id) {
                    return Err(eyre!("invalid device id"));
                }
                println!("Will unregister device {id} from realm {}.", cfg.realm.name);
                if !non_interactive {
                    let ok = ask_for_confirmation("Do you want to continue?")?;
                    if !ok {
                        return Ok(());
                    }
                }
                client.unregister_device(&cfg.realm.name, &id).await?;
                println!("ok");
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
