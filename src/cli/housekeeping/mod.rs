//! `cleactl housekeeping` subcommands (`realms list|show|create`).

use std::collections::BTreeMap;
use std::fs;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{Args, Subcommand};
use eyre::{Context, eyre};
use url::Url;

use crate::api::auth::{extract_public_key_pem, generate_ecdsa_p256_keypair};
use crate::api::housekeeping::CreateRealmRequest;
use crate::api::{AstarteClient, CurlPrintedError, ServiceUrls, resolve_auth_token};
use crate::config::context::{ContextFile, RealmConfiguration, save_context_configuration};
use crate::config::{
    GlobalOverrides, ResolvedConfig, find_matching_cluster, update_base_config_with_context,
};
use crate::output::prompt::ask_for_confirmation;
use crate::output::table::TabWriter;

#[derive(Debug, Args)]
#[command(about = "Interact with Housekeeping API")]
pub struct HousekeepingCmd {
    /// Path to housekeeping private key to generate JWT for authentication
    #[arg(
        short = 'k',
        long = "housekeeping-key",
        global = true,
        default_value = ""
    )]
    pub housekeeping_key: String,
    /// Housekeeping API base URL
    #[arg(long = "housekeeping-url", global = true, default_value = "")]
    pub housekeeping_url: String,
    /// When set, prints a curl command instead of running the HTTP request
    #[arg(long = "to-curl", global = true, default_value_t = false)]
    pub to_curl: bool,
    #[command(subcommand)]
    pub command: HousekeepingSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum HousekeepingSubcommand {
    /// Manage Realms
    #[command(alias = "realm")]
    Realms(RealmsCmd),
}

#[derive(Debug, Args)]
pub struct RealmsCmd {
    #[command(subcommand)]
    pub command: RealmsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum RealmsSubcommand {
    /// List realms
    #[command(alias = "ls")]
    List,
    /// Show realm
    Show { realm_name: String },
    /// Create realm
    Create(RealmCreateArgs),
}

#[derive(Debug, Args)]
pub struct RealmCreateArgs {
    pub realm_name: String,
    /// Path to PEM encoded private key for the realm (mutually exclusive with --realm-public-key)
    #[arg(long = "realm-private-key", default_value = "")]
    pub realm_private_key: String,
    /// Path to PEM encoded public key for the realm (mutually exclusive with --realm-private-key)
    #[arg(long = "realm-public-key", default_value = "")]
    pub realm_public_key: String,
    /// Replication factor for SimpleStrategy
    #[arg(short = 'r', long = "replication-factor", default_value_t = 0)]
    pub replication_factor: i64,
    /// Datacenter replication factors (<dc>:<rf>) for NetworkTopologyStrategy
    #[arg(short = 'd', long = "datacenter-replication", value_delimiter = ',')]
    pub datacenter_replication: Vec<String>,
    /// Non-interactive mode, answer yes to confirmation prompts
    #[arg(short = 'y', long = "non-interactive", default_value_t = false)]
    pub non_interactive: bool,
}

pub async fn handle_housekeeping(
    cmd: HousekeepingCmd,
    globals: &GlobalOverrides,
) -> eyre::Result<()> {
    let mut cfg = ResolvedConfig::load(globals);
    if !cmd.housekeeping_key.is_empty() {
        cfg.housekeeping_key_file = cmd.housekeeping_key.clone();
    }
    if !cmd.housekeeping_url.is_empty() {
        cfg.individual_urls.housekeeping = cmd.housekeeping_url.clone();
    }

    let token = resolve_auth_token(
        &cfg.token,
        &cfg.housekeeping_key_file,
        &cfg.housekeeping.key,
        &cfg.housekeeping.token,
        "housekeeping-key-file",
    )?;

    let urls = ServiceUrls::from_config(&cfg.url, &cfg.individual_urls.housekeeping, "", "", "")?;
    let client = AstarteClient::new(urls, token, cfg.ignore_ssl_errors, cmd.to_curl)?;

    match cmd.command {
        HousekeepingSubcommand::Realms(r) => handle_realms(r, &client, &cfg).await,
    }
}

async fn handle_realms(
    cmd: RealmsCmd,
    client: &AstarteClient,
    cfg: &ResolvedConfig,
) -> eyre::Result<()> {
    let res = match cmd.command {
        RealmsSubcommand::List => {
            let realms = client.list_realms().await?;
            println!("[{}]", realms.join(" "));
            Ok(())
        }
        RealmsSubcommand::Show { realm_name } => {
            let details = client.get_realm(&realm_name).await?;
            println!("{details:#?}");
            Ok(())
        }
        RealmsSubcommand::Create(args) => handle_create_realm(args, client, cfg).await,
    };

    if let Err(err) = res {
        if err.downcast_ref::<CurlPrintedError>().is_some() {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

async fn handle_create_realm(
    args: RealmCreateArgs,
    client: &AstarteClient,
    cfg: &ResolvedConfig,
) -> eyre::Result<()> {
    if !args.realm_private_key.is_empty() && !args.realm_public_key.is_empty() {
        return Err(eyre!(
            "when passing --realm-private-key, --realm-public-key should not be specified"
        ));
    }
    if args.replication_factor > 0 && !args.datacenter_replication.is_empty() {
        return Err(eyre!(
            "replication-factor and datacenter-replication are mutually exclusive, you only have to specify one"
        ));
    }

    let mut dc_replications: BTreeMap<String, i64> = BTreeMap::new();
    for item in &args.datacenter_replication {
        let mut parts = item.splitn(2, ':');
        let dc = parts.next().unwrap_or("");
        let rf_str = parts
            .next()
            .ok_or_else(|| eyre!("invalid datacenter replication '{item}', expected <dc>:<rf>"))?;
        let rf: i64 = rf_str
            .parse()
            .wrap_err_with(|| format!("invalid replication factor '{rf_str}'"))?;
        dc_replications.insert(dc.to_string(), rf);
    }

    let cluster_match =
        find_matching_cluster(&cfg.config_dir, &cfg.individual_urls.housekeeping, &cfg.url);
    let create_context = cluster_match.is_some() && args.realm_public_key.is_empty();

    let url_str = if !cfg.individual_urls.housekeeping.is_empty() {
        cfg.individual_urls.housekeeping.as_str()
    } else {
        cfg.url.as_str()
    };
    let parsed_url = Url::parse(url_str)?;
    let host = parsed_url.host_str().unwrap_or("");
    let context_name = format!("{host}-realm-{}", args.realm_name);

    println!("Will create Astarte Realm with following parameters:");
    let mut tw = TabWriter::new(4);
    tw.row(["Astarte Cluster API Host:", host]);
    tw.row(["Realm name:", &args.realm_name]);
    if !dc_replications.is_empty() {
        for (idx, (dc, rf)) in dc_replications.iter().enumerate() {
            let label = if idx == 0 {
                "Datacenter replications:"
            } else {
                ""
            };
            tw.row([label, &format!("{dc}: {rf}")]);
        }
    } else {
        let rf = if args.replication_factor == 0 {
            1
        } else {
            args.replication_factor
        };
        tw.row(["Replication factor:", &rf.to_string()]);
    }
    if create_context {
        tw.row(["Astarte Context:", &context_name]);
    }
    print!("{}", tw.render());

    if !create_context {
        println!(
            "Will not create an Astarte context - to do so, you need to have a matching Astarte Cluster configuration and supply a private key for the Realm.\n"
        );
    }
    let key_auto_generated = args.realm_private_key.is_empty() && args.realm_public_key.is_empty();
    if key_auto_generated {
        if create_context {
            println!(
                "A new private key will be generated for this realm and saved in your configuration."
            );
            println!(
                "You will be able to access it with \"astartectl config contexts get-realm-key {context_name}\".\n"
            );
        } else {
            println!(
                "A new private key will be generated for this realm and printed after successful Realm creation.\n"
            );
        }
    }

    if !args.non_interactive {
        let ok = ask_for_confirmation("Do you want to continue?").unwrap_or(false);
        if !ok {
            return Ok(());
        }
    }

    let (private_key_pem, public_key_pem) = if !args.realm_public_key.is_empty() {
        let pub_bytes = fs::read_to_string(&args.realm_public_key)
            .wrap_err_with(|| format!("failed to read {}", args.realm_public_key))?;
        (None, pub_bytes)
    } else if !args.realm_private_key.is_empty() {
        let priv_bytes = fs::read(&args.realm_private_key)
            .wrap_err_with(|| format!("failed to read {}", args.realm_private_key))?;
        let pub_pem = extract_public_key_pem(&priv_bytes)?;
        (Some(priv_bytes), pub_pem)
    } else {
        let (priv_pem, pub_pem) = generate_ecdsa_p256_keypair()?;
        (Some(priv_pem.into_bytes()), pub_pem)
    };

    let (replication_class, replication_factor, datacenter_replication_factors) =
        if args.replication_factor > 0 {
            (
                Some("SimpleStrategy".to_string()),
                Some(args.replication_factor),
                None,
            )
        } else if !dc_replications.is_empty() {
            (
                Some("NetworkTopologyStrategy".to_string()),
                None,
                Some(dc_replications),
            )
        } else {
            (None, None, None)
        };

    client
        .create_realm(CreateRealmRequest {
            realm_name: args.realm_name.clone(),
            jwt_public_key_pem: public_key_pem,
            replication_class,
            replication_factor,
            datacenter_replication_factors,
        })
        .await?;

    println!("Realm {} created successfully!", args.realm_name);

    if !create_context {
        if key_auto_generated && let Some(priv_bytes) = &private_key_pem {
            println!(
                "\nThis is your Realm's private key. Make sure you store it somewhere safe.\n"
            );
            println!("{}", String::from_utf8_lossy(priv_bytes));
        }
        return Ok(());
    }

    if let (Some(cluster_name), Some(priv_bytes)) = (cluster_match, private_key_pem) {
        let ctx_file = ContextFile {
            cluster: cluster_name,
            realm: RealmConfiguration {
                name: args.realm_name,
                key: STANDARD.encode(&priv_bytes),
                token: String::new(),
            },
        };
        match save_context_configuration(&cfg.config_dir, &context_name, &ctx_file, true) {
            Ok(()) => {
                println!("Context {context_name} created successfully");
                update_base_config_with_context(&cfg.config_dir, &context_name)?;
            }
            Err(err) => {
                eprintln!("Could not save cluster configuration: {err}");
                if key_auto_generated {
                    eprintln!("Dumping private key for reference");
                    println!("{}", String::from_utf8_lossy(&priv_bytes));
                }
            }
        }
    }

    Ok(())
}
