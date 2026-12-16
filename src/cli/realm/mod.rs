//! `cleactl realm-management` subcommands (`interfaces`, `triggers`, `trigger-policies`).

use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use astarte_interfaces::Interface;
use clap::{Args, Subcommand};
use eyre::{Context, eyre};
use serde_json::Value;

use crate::api::{AstarteClient, CurlPrintedError, ServiceUrls, resolve_auth_token};
use crate::config::{GlobalOverrides, ResolvedConfig};
use crate::models::trigger::AstarteTrigger;
use crate::output::prompt::ask_for_confirmation;

#[derive(Debug, Args)]
#[command(about = "Interact with Realm Management API")]
pub struct RealmManagementCmd {
    /// Path to realm private key to generate JWT for authentication
    #[arg(short = 'k', long = "realm-key", global = true, default_value = "")]
    pub realm_key: String,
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
    pub command: RealmManagementSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum RealmManagementSubcommand {
    /// Manage interfaces
    #[command(alias = "interface")]
    Interfaces(InterfacesCmd),
    /// Manage triggers
    #[command(alias = "trigger")]
    Triggers(TriggersCmd),
    /// Manage trigger delivery policies
    #[command(alias = "trigger-policy")]
    TriggerPolicies(TriggerPoliciesCmd),
}

#[derive(Debug, Args)]
pub struct InterfacesCmd {
    #[command(subcommand)]
    pub command: InterfacesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum InterfacesSubcommand {
    /// List interfaces
    #[command(alias = "ls")]
    List,
    /// List major versions of an interface
    Versions { interface_name: String },
    /// Show interface
    Show {
        interface_name: String,
        interface_major: i32,
    },
    /// Install interface
    Install { interface_file: String },
    /// Delete draft interface (major version 0)
    #[command(alias = "del")]
    Delete { interface_name: String },
    /// Update interface
    Update { interface_file: String },
    /// Synchronize interfaces in realm with local files
    Sync {
        #[arg(required = true)]
        interface_files: Vec<String>,
        /// Non-interactive mode, answer yes to confirmation prompts
        #[arg(short = 'y', long = "non-interactive", default_value_t = false)]
        non_interactive: bool,
    },
    /// Save all interfaces from the realm to local files
    Save { destination_path: Option<String> },
}

#[derive(Debug, Args)]
pub struct TriggersCmd {
    #[command(subcommand)]
    pub command: TriggersSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum TriggersSubcommand {
    /// List triggers
    #[command(alias = "ls")]
    List,
    /// Show trigger
    Show { trigger_name: String },
    /// Install trigger
    Install { trigger_file: String },
    /// Delete trigger
    #[command(alias = "del")]
    Delete { trigger_name: String },
    /// Save all triggers from the realm to local files
    Save { destination_path: Option<String> },
    /// Synchronize triggers in realm with local files
    Sync {
        #[arg(required = true)]
        trigger_files: Vec<String>,
        /// Delete and recreate existing triggers
        #[arg(long = "force", default_value_t = false)]
        force: bool,
    },
}

#[derive(Debug, Args)]
pub struct TriggerPoliciesCmd {
    #[command(subcommand)]
    pub command: TriggerPoliciesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum TriggerPoliciesSubcommand {
    /// List trigger delivery policies
    #[command(alias = "ls")]
    List,
    /// Show trigger delivery policy
    Show { trigger_policy_name: String },
    /// Install trigger delivery policy
    Install { trigger_policy_file: String },
    /// Delete trigger delivery policy
    #[command(alias = "del")]
    Delete { trigger_policy_name: String },
}

pub async fn handle_realm_management(
    cmd: RealmManagementCmd,
    globals: &GlobalOverrides,
) -> eyre::Result<()> {
    let mut cfg = ResolvedConfig::load(globals);
    if !cmd.realm_key.is_empty() {
        cfg.realm_key_file = cmd.realm_key.clone();
    }
    if !cmd.realm_management_url.is_empty() {
        cfg.individual_urls.realm_management = cmd.realm_management_url.clone();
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
    let urls =
        ServiceUrls::from_config(&cfg.url, "", &cfg.individual_urls.realm_management, "", "")?;
    let client = AstarteClient::new(urls, token, cfg.ignore_ssl_errors, cmd.to_curl)?;
    let realm = &cfg.realm.name;

    let res = match cmd.command {
        RealmManagementSubcommand::Interfaces(ic) => {
            handle_interfaces(ic, &client, realm, cmd.to_curl).await
        }
        RealmManagementSubcommand::Triggers(tc) => {
            handle_triggers(tc, &client, realm, cmd.to_curl).await
        }
        RealmManagementSubcommand::TriggerPolicies(pc) => {
            handle_trigger_policies(pc, &client, realm).await
        }
    };

    if let Err(err) = res {
        if err.downcast_ref::<CurlPrintedError>().is_some() {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

async fn handle_interfaces(
    cmd: InterfacesCmd,
    client: &AstarteClient,
    realm: &str,
    to_curl: bool,
) -> eyre::Result<()> {
    match cmd.command {
        InterfacesSubcommand::List => {
            let list = client.list_interfaces(realm).await?;
            println!("[{}]", list.join(" "));
            Ok(())
        }
        InterfacesSubcommand::Versions { interface_name } => {
            let versions = client
                .list_interface_major_versions(realm, &interface_name)
                .await?;
            let formatted: Vec<String> = versions.iter().map(ToString::to_string).collect();
            println!("[{}]", formatted.join(" "));
            Ok(())
        }
        InterfacesSubcommand::Show {
            interface_name,
            interface_major,
        } => {
            let iface = client
                .get_interface_json(realm, &interface_name, interface_major)
                .await?;
            println!("{}", serde_json::to_string_pretty(&iface)?);
            Ok(())
        }
        InterfacesSubcommand::Install { interface_file } => {
            let raw = fs::read_to_string(&interface_file)
                .wrap_err_with(|| format!("failed to read {interface_file}"))?;
            let _: Interface = Interface::from_str(&raw)
                .wrap_err_with(|| format!("invalid interface in {interface_file}"))?;
            let json: Value = serde_json::from_str(&raw)?;
            client.install_interface(realm, &json).await?;
            println!("ok");
            Ok(())
        }
        InterfacesSubcommand::Delete { interface_name } => {
            client.delete_interface(realm, &interface_name, 0).await?;
            println!("ok");
            Ok(())
        }
        InterfacesSubcommand::Update { interface_file } => {
            let raw = fs::read_to_string(&interface_file)
                .wrap_err_with(|| format!("failed to read {interface_file}"))?;
            let parsed = Interface::from_str(&raw)
                .wrap_err_with(|| format!("invalid interface in {interface_file}"))?;
            let json: Value = serde_json::from_str(&raw)?;
            client
                .update_interface(
                    realm,
                    parsed.interface_name(),
                    parsed.version_major(),
                    &json,
                )
                .await?;
            println!("ok");
            Ok(())
        }
        InterfacesSubcommand::Sync {
            interface_files,
            non_interactive,
        } => {
            if to_curl {
                println!(
                    "'interfaces sync' does not support the --to-curl option.\nInstall or update your interfaces one by one with 'interfaces install' or 'interface update'."
                );
                std::process::exit(1);
            }
            let mut to_install: Vec<(Interface, Value)> = Vec::new();
            let mut to_update: Vec<(Interface, Value)> = Vec::new();

            for file in &interface_files {
                let raw =
                    fs::read_to_string(file).wrap_err_with(|| format!("failed to read {file}"))?;
                let local = Interface::from_str(&raw)
                    .wrap_err_with(|| format!("invalid interface in {file}"))?;
                let json: Value = serde_json::from_str(&raw)?;

                match client
                    .get_interface_json(realm, local.interface_name(), local.version_major())
                    .await
                {
                    Ok(remote_json) => {
                        let remote: Interface = serde_json::from_value(remote_json)
                            .wrap_err("invalid remote interface")?;
                        if remote.version_minor() < local.version_minor() {
                            to_update.push((local, json));
                        } else if remote.version_minor() > local.version_minor() {
                            eprintln!(
                                "warn: Interface {} has version {}.{} in the realm and {}.{} in the local file",
                                local.interface_name(),
                                remote.version_major(),
                                remote.version_minor(),
                                local.version_major(),
                                local.version_minor()
                            );
                        }
                    }
                    Err(_) => {
                        to_install.push((local, json));
                    }
                }
            }

            if to_install.is_empty() && to_update.is_empty() {
                println!("Your realm is in sync with the provided interface files");
                return Ok(());
            }

            println!("The following actions will be taken:\n");
            for (iface, _) in &to_install {
                println!(
                    "Will install interface {} version {}.{}",
                    iface.interface_name(),
                    iface.version_major(),
                    iface.version_minor()
                );
            }
            for (iface, _) in &to_update {
                println!(
                    "Will update interface {} to version {}.{}",
                    iface.interface_name(),
                    iface.version_major(),
                    iface.version_minor()
                );
            }
            println!();

            if !non_interactive {
                let ok = ask_for_confirmation("Do you want to continue?").unwrap_or(false);
                if !ok {
                    return Ok(());
                }
            }

            for (iface, json) in to_install {
                match client.install_interface(realm, &json).await {
                    Ok(()) => {
                        println!(
                            "Interface {} installed successfully",
                            iface.interface_name()
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "Could not install interface {}: {err}",
                            iface.interface_name()
                        );
                    }
                }
            }
            for (iface, json) in to_update {
                match client
                    .update_interface(realm, iface.interface_name(), iface.version_major(), &json)
                    .await
                {
                    Ok(()) => {
                        println!(
                            "Interface {} updated successfully to version {}.{}",
                            iface.interface_name(),
                            iface.version_major(),
                            iface.version_minor()
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "Could not update interface {}: {err}",
                            iface.interface_name()
                        );
                    }
                }
            }
            Ok(())
        }
        InterfacesSubcommand::Save { destination_path } => {
            if to_curl {
                println!(
                    "'interfaces save' does not support the --to-curl option. Use 'interfaces list' to get the interfaces in your realm, 'interfaces versions' to get their versions, and 'interfaces show' to get the content of an interface."
                );
                std::process::exit(1);
            }
            let target_dir = match destination_path {
                Some(p) => PathBuf::from(p),
                None => std::env::current_dir()?,
            };
            let names = client.list_interfaces(realm).await?;
            for name in names {
                let versions = client.list_interface_major_versions(realm, &name).await?;
                for v in versions {
                    let json = client.get_interface_json(realm, &name, v).await?;
                    let pretty = serde_json::to_string_pretty(&json)?;
                    let out_path = target_dir.join(format!("{name}_v{v}.json"));
                    fs::write(&out_path, pretty)
                        .wrap_err_with(|| format!("failed to write {}", out_path.display()))?;
                }
            }
            Ok(())
        }
    }
}

async fn handle_triggers(
    cmd: TriggersCmd,
    client: &AstarteClient,
    realm: &str,
    to_curl: bool,
) -> eyre::Result<()> {
    match cmd.command {
        TriggersSubcommand::List => {
            let list = client.list_triggers(realm).await?;
            println!("[{}]", list.join(" "));
            Ok(())
        }
        TriggersSubcommand::Show { trigger_name } => {
            let trigger = client.get_trigger(realm, &trigger_name).await?;
            println!("{}", serde_json::to_string_pretty(&trigger)?);
            Ok(())
        }
        TriggersSubcommand::Install { trigger_file } => {
            let trigger = AstarteTrigger::parse_from_file(Path::new(&trigger_file))?;
            client.install_trigger(realm, &trigger).await?;
            println!("ok");
            Ok(())
        }
        TriggersSubcommand::Delete { trigger_name } => {
            client.delete_trigger(realm, &trigger_name).await?;
            println!("ok");
            Ok(())
        }
        TriggersSubcommand::Save { destination_path } => {
            if to_curl {
                println!(
                    "'triggers save' does not support the --to-curl option. Use 'triggers list' to get the triggers in your realm and 'triggers show' to get the content of a trigger."
                );
                std::process::exit(1);
            }
            let target_dir = match destination_path {
                Some(p) => PathBuf::from(p),
                None => std::env::current_dir()?,
            };
            let names = client.list_triggers(realm).await?;
            for name in names {
                let trigger = client.get_trigger(realm, &name).await?;
                let pretty = serde_json::to_string_pretty(&trigger)?;
                let out_path = target_dir.join(format!("{name}.json"));
                fs::write(&out_path, pretty)
                    .wrap_err_with(|| format!("failed to write {}", out_path.display()))?;
            }
            Ok(())
        }
        TriggersSubcommand::Sync {
            trigger_files,
            force,
        } => {
            if to_curl {
                println!(
                    "'triggers sync' does not support the --to-curl option. Install your triggers one by one with 'triggers install'."
                );
                std::process::exit(1);
            }

            let mut invalid: Vec<String> = Vec::new();
            let mut to_install: Vec<AstarteTrigger> = Vec::new();
            let mut to_update: Vec<AstarteTrigger> = Vec::new();

            for file in &trigger_files {
                if !Path::new(file).exists() {
                    return Err(eyre!("failed to read trigger file {file}"));
                }
                match AstarteTrigger::parse_from_file(Path::new(file)) {
                    Ok(trigger) => {
                        if client.get_trigger(realm, &trigger.name).await.is_ok() {
                            to_update.push(trigger);
                        } else {
                            to_install.push(trigger);
                        }
                    }
                    Err(_) => {
                        invalid.push(file.clone());
                    }
                }
            }

            println!(
                "The following triggers are invalid and thus will not be processed: {invalid:?} "
            );

            if !to_install.is_empty() {
                let names: Vec<&str> = to_install.iter().map(|t| t.name.as_str()).collect();
                println!("The following new triggers will be installed: {names:?} ");
                if !ask_for_confirmation("Do you want to continue?").unwrap_or(false) {
                    print!("aborting");
                    return Ok(());
                }
                for trigger in to_install {
                    match client.install_trigger(realm, &trigger).await {
                        Ok(()) => println!("trigger {} installed successfully", trigger.name),
                        Err(err) => {
                            eprintln!("Could not install trigger {}: {err}", trigger.name)
                        }
                    }
                }
            }

            if !to_update.is_empty() {
                let names: Vec<&str> = to_update.iter().map(|t| t.name.as_str()).collect();
                if force {
                    println!(
                        "The following triggers already exists and WILL be DELETED and RECREATED: {names:?} "
                    );
                    if !ask_for_confirmation("Do you want to continue?").unwrap_or(false) {
                        print!("aborting");
                        return Ok(());
                    }
                    for trigger in to_update {
                        if let Err(err) = client.delete_trigger(realm, &trigger.name).await {
                            eprintln!("Could not delete trigger {}: {err}", trigger.name);
                            continue;
                        }
                        match client.install_trigger(realm, &trigger).await {
                            Ok(()) => println!("trigger {} updated successfully", trigger.name),
                            Err(err) => {
                                eprintln!("Could not install trigger {}: {err}", trigger.name)
                            }
                        }
                    }
                } else {
                    println!(
                        "The following triggers already exists and WILL NOT be updated: {names:?} "
                    );
                }
            }

            Ok(())
        }
    }
}

async fn handle_trigger_policies(
    cmd: TriggerPoliciesCmd,
    client: &AstarteClient,
    realm: &str,
) -> eyre::Result<()> {
    match cmd.command {
        TriggerPoliciesSubcommand::List => {
            let list = client.list_trigger_policies(realm).await?;
            println!("[{}]", list.join(" "));
            Ok(())
        }
        TriggerPoliciesSubcommand::Show {
            trigger_policy_name,
        } => {
            let policy = client
                .get_trigger_policy(realm, &trigger_policy_name)
                .await?;
            println!("{}", serde_json::to_string_pretty(&policy)?);
            Ok(())
        }
        TriggerPoliciesSubcommand::Install {
            trigger_policy_file,
        } => {
            let raw = fs::read_to_string(&trigger_policy_file)
                .wrap_err_with(|| format!("failed to read {trigger_policy_file}"))?;
            let policy: Value =
                serde_json::from_str(&raw).wrap_err("invalid trigger policy JSON")?;
            if let Err(err) = client.install_trigger_policy(realm, &policy).await {
                println!("Something went wrong, check error description below");
                println!("{err}");
                return Err(err);
            }
            println!("ok");
            Ok(())
        }
        TriggerPoliciesSubcommand::Delete {
            trigger_policy_name,
        } => {
            client
                .delete_trigger_policy(realm, &trigger_policy_name)
                .await?;
            println!("ok");
            Ok(())
        }
    }
}
