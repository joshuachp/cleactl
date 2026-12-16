//! `cleactl config` subcommands (clusters, contexts, current-context, current-cluster,
//! set-current-context, import, export).

use std::fs;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{Args, Subcommand};
use eyre::{Context, eyre};

use crate::config::bundle::{Bundle, create_bundle_from_directory, load_bundle_to_directory};
use crate::config::cluster::{
    ClusterFile, delete_cluster_configuration, list_cluster_configurations,
    load_cluster_configuration, save_cluster_configuration,
};
use crate::config::context::{
    ContextFile, delete_context_configuration, list_context_configurations,
    load_context_configuration, save_context_configuration,
};
use crate::config::{
    GlobalOverrides, get_base_config, get_config_dir, update_base_config_with_context,
};
use crate::output::prompt::ask_for_confirmation;
use crate::output::table::TabWriter;

#[derive(Debug, Args)]
#[command(about = "Manage local astartectl configuration")]
pub struct ConfigCmd {
    #[command(subcommand)]
    pub command: ConfigSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigSubcommand {
    /// Manage clusters
    #[command(alias = "cluster")]
    Clusters(ClustersCmd),
    /// Manage contexts
    #[command(alias = "context")]
    Contexts(ContextsCmd),
    /// Shows the current astartectl configuration context
    #[command(alias = "get-current-context")]
    CurrentContext,
    /// Shows the cluster being used by the current astartectl configuration context
    #[command(alias = "get-current-cluster")]
    CurrentCluster,
    /// Sets the current astartectl configuration context
    #[command(alias = "use-context")]
    SetCurrentContext {
        /// Context name to activate
        context: String,
    },
    /// Import configuration file
    Import(ImportArgs),
    /// Export current astartectl configuration
    Export(ExportArgs),
}

#[derive(Debug, Args)]
pub struct ClustersCmd {
    #[command(subcommand)]
    pub command: ClustersSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ClustersSubcommand {
    /// List clusters
    #[command(alias = "ls")]
    List,
    /// Show cluster
    Show { cluster_name: String },
    /// Get the Housekeeping key from a cluster
    GetHousekeepingKey {
        cluster_name: String,
        /// If specified, housekeeping key will be saved to specified file
        #[arg(short = 'o', long = "output", default_value = "")]
        output: String,
    },
    /// Create cluster
    Create(ClusterMutationArgs),
    /// Update cluster
    Update(ClusterMutationArgs),
    /// Delete cluster
    #[command(alias = "del")]
    Delete { cluster_name: String },
}

#[derive(Debug, Args)]
pub struct ClusterMutationArgs {
    pub cluster_name: String,
    /// Path to PEM encoded private key used as housekeeping key
    #[arg(short = 'k', long = "housekeeping-key", default_value = "")]
    pub housekeeping_key: String,
    /// A JWT token used to authenticate against housekeeping. To be provided if key is not available
    #[arg(long = "housekeeping-token", default_value = "")]
    pub housekeeping_token: String,
    /// The base API URL for the Astarte Cluster
    #[arg(long = "api-url", default_value = "")]
    pub api_url: String,
    /// The Appengine API URL for the Astarte Cluster
    #[arg(long = "appengine-url", default_value = "")]
    pub appengine_url: String,
    /// The Flow API URL for the Astarte Cluster
    #[arg(long = "flow-url", default_value = "")]
    pub flow_url: String,
    /// The Housekeeping API URL for the Astarte Cluster
    #[arg(long = "housekeeping-url", default_value = "")]
    pub housekeeping_url: String,
    /// The Pairing API URL for the Astarte Cluster
    #[arg(long = "pairing-url", default_value = "")]
    pub pairing_url: String,
    /// The Realm Management API URL for the Astarte Cluster
    #[arg(long = "realm-management-url", default_value = "")]
    pub realm_management_url: String,
}

#[derive(Debug, Args)]
pub struct ContextsCmd {
    #[command(subcommand)]
    pub command: ContextsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ContextsSubcommand {
    /// List contexts
    #[command(alias = "ls")]
    List,
    /// Show context
    Show { context_name: String },
    /// Get the Realm key from a context
    GetRealmKey {
        context_name: String,
        /// If specified, private key will be saved to specified file
        #[arg(short = 'o', long = "output", default_value = "")]
        output: String,
    },
    /// Create context
    Create(ContextCreateArgs),
    /// Update context
    Update(ContextUpdateArgs),
    /// Delete context
    #[command(alias = "del")]
    Delete { context_name: String },
}

#[derive(Debug, Args)]
pub struct ContextCreateArgs {
    pub context_name: String,
    /// Path to PEM encoded private key used as realm key
    #[arg(short = 'k', long = "realm-private-key", default_value = "")]
    pub realm_private_key: String,
    /// Realm name to which the context should be associated to
    #[arg(short = 'r', long = "realm-name", default_value = "")]
    pub realm_name: String,
    /// A JWT token used to authenticate against the realm. To be provided if key is not available
    #[arg(long = "realm-token", default_value = "")]
    pub realm_token: String,
    /// The cluster name the context should refer to. Must be an existing astartectl cluster
    #[arg(short = 'c', long = "cluster", required = true)]
    pub cluster: String,
    /// When specified, activates the context upon its creation
    #[arg(short = 'a', long = "activate", default_value_t = false)]
    pub activate: bool,
}

#[derive(Debug, Args)]
pub struct ContextUpdateArgs {
    pub context_name: String,
    /// Path to PEM encoded private key used as realm key
    #[arg(short = 'k', long = "realm-private-key", default_value = "")]
    pub realm_private_key: String,
    /// Realm name to which the context should be associated to
    #[arg(short = 'r', long = "realm-name", default_value = "")]
    pub realm_name: String,
    /// A JWT token used to authenticate against the realm. To be provided if key is not available
    #[arg(long = "realm-token", default_value = "")]
    pub realm_token: String,
    /// The cluster name the context should refer to. Must be an existing astartectl cluster
    #[arg(short = 'c', long = "cluster", default_value = "")]
    pub cluster: String,
    /// When specified, activates the context after updating it
    #[arg(short = 'a', long = "activate", default_value_t = false)]
    pub activate: bool,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    pub config_file: String,
    /// When specified, overwrites existing clusters or contexts with matching filenames
    #[arg(long = "overwrite", default_value_t = false)]
    pub overwrite: bool,
    /// A list of clusters to be imported, comma separated
    #[arg(long = "clusters", value_delimiter = ',')]
    pub clusters: Vec<String>,
    /// A list of contexts to be imported, comma separated
    #[arg(long = "contexts", value_delimiter = ',')]
    pub contexts: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// If specified, configuration will be exported to specified file
    #[arg(short = 'o', long = "output", default_value = "")]
    pub output: String,
    /// A list of clusters to be exported, comma separated
    #[arg(long = "clusters", value_delimiter = ',')]
    pub clusters: Vec<String>,
    /// A list of contexts to be exported, comma separated
    #[arg(long = "contexts", value_delimiter = ',')]
    pub contexts: Vec<String>,
}

pub fn handle_config(cmd: ConfigCmd, globals: &GlobalOverrides) -> eyre::Result<()> {
    let config_dir = get_config_dir(globals.config_dir.as_deref());
    match cmd.command {
        ConfigSubcommand::Clusters(c) => handle_clusters(c, &config_dir),
        ConfigSubcommand::Contexts(c) => handle_contexts(c, &config_dir),
        ConfigSubcommand::CurrentContext => {
            let base = get_base_config(&config_dir)?;
            println!("{}", base.current_context);
            Ok(())
        }
        ConfigSubcommand::CurrentCluster => {
            let base = get_base_config(&config_dir)?;
            let ctx = load_context_configuration(&config_dir, &base.current_context)?;
            println!("{}", ctx.cluster);
            Ok(())
        }
        ConfigSubcommand::SetCurrentContext { context } => {
            update_base_config_with_context(&config_dir, &context)?;
            println!("Context switched to {context}");
            Ok(())
        }
        ConfigSubcommand::Import(args) => {
            let raw = fs::read(&args.config_file)
                .wrap_err_with(|| format!("failed to read {}", args.config_file))?;
            let bundle: Bundle = serde_json::from_slice(&raw)
                .wrap_err("failed to parse configuration bundle JSON")?;
            load_bundle_to_directory(
                &bundle,
                &config_dir,
                &args.clusters,
                &args.contexts,
                args.overwrite,
            )?;
            println!("Configuration imported successfully.");
            Ok(())
        }
        ConfigSubcommand::Export(args) => {
            let bundle = create_bundle_from_directory(&config_dir, &args.clusters, &args.contexts)?;
            let json = serde_json::to_string(&bundle)?;
            if args.output.is_empty() {
                println!("{json}");
            } else {
                fs::write(&args.output, json)
                    .wrap_err_with(|| format!("failed to write {}", args.output))?;
            }
            Ok(())
        }
    }
}

fn handle_clusters(cmd: ClustersCmd, config_dir: &Path) -> eyre::Result<()> {
    match cmd.command {
        ClustersSubcommand::List => {
            let clusters = list_cluster_configurations(config_dir)?;
            let mut tw = TabWriter::new(4).discard_empty_columns(true);
            tw.row(["CLUSTER NAME", "API URL(S)"]);
            for name in clusters {
                let cluster = load_cluster_configuration(config_dir, &name)?;
                if !cluster.url.is_empty() {
                    tw.row([name.as_str(), cluster.url.as_str()]);
                } else {
                    tw.row([
                        name.as_str(),
                        &format!("Appengine: {}", cluster.individual_urls.appengine),
                    ]);
                    tw.row(["", &format!("Flow: {}", cluster.individual_urls.flow)]);
                    tw.row([
                        "",
                        &format!("Housekeeping: {}", cluster.individual_urls.housekeeping),
                    ]);
                    tw.row(["", &format!("Pairing: {}", cluster.individual_urls.pairing)]);
                    tw.row([
                        "",
                        &format!(
                            "Realm Management: {}",
                            cluster.individual_urls.realm_management
                        ),
                    ]);
                }
            }
            print!("{}", tw.render());
            Ok(())
        }
        ClustersSubcommand::Show { cluster_name } => {
            let cluster = load_cluster_configuration(config_dir, &cluster_name)?;
            let mut tw = TabWriter::new(4);
            if !cluster.url.is_empty() {
                tw.row(["Astarte API URL:", cluster.url.as_str()]);
            } else {
                tw.row([
                    "Astarte Individual API URLs:",
                    &format!("Appengine: {}", cluster.individual_urls.appengine),
                ]);
                tw.row(["", &format!("Flow: {}", cluster.individual_urls.flow)]);
                tw.row([
                    "",
                    &format!("Housekeeping: {}", cluster.individual_urls.housekeeping),
                ]);
                tw.row(["", &format!("Pairing: {}", cluster.individual_urls.pairing)]);
                tw.row([
                    "",
                    &format!(
                        "Realm Management: {}",
                        cluster.individual_urls.realm_management
                    ),
                ]);
            }
            let auth = if !cluster.housekeeping.key.is_empty() {
                "Key"
            } else if !cluster.housekeeping.token.is_empty() {
                "Token"
            } else {
                "None"
            };
            tw.row(["Housekeeping Authentication:", auth]);
            print!("{}", tw.render());
            Ok(())
        }
        ClustersSubcommand::GetHousekeepingKey {
            cluster_name,
            output,
        } => {
            let cluster = load_cluster_configuration(config_dir, &cluster_name)?;
            if cluster.housekeeping.key.is_empty() {
                eprintln!("Cluster {cluster_name} has no Housekeeping Key associated");
            }
            let decoded = STANDARD
                .decode(cluster.housekeeping.key.trim())
                .wrap_err("failed to decode housekeeping key")?;
            if output.is_empty() {
                println!("{}", String::from_utf8_lossy(&decoded));
            } else {
                fs::write(&output, &decoded)
                    .wrap_err_with(|| format!("failed to write {output}"))?;
            }
            Ok(())
        }
        ClustersSubcommand::Create(args) => perform_cluster_mutation(config_dir, args, false),
        ClustersSubcommand::Update(args) => perform_cluster_mutation(config_dir, args, true),
        ClustersSubcommand::Delete { cluster_name } => {
            load_cluster_configuration(config_dir, &cluster_name)?;
            let confirmed = ask_for_confirmation(&format!(
                "Will delete cluster {cluster_name}. Are you sure you want to continue?"
            ))
            .unwrap_or(false);
            if !confirmed {
                return Ok(());
            }
            delete_cluster_configuration(config_dir, &cluster_name)?;
            println!("Cluster {cluster_name} deleted successfully");
            Ok(())
        }
    }
}

fn perform_cluster_mutation(
    config_dir: &Path,
    args: ClusterMutationArgs,
    is_update: bool,
) -> eyre::Result<()> {
    let individual_specified = !args.appengine_url.is_empty()
        || !args.flow_url.is_empty()
        || !args.housekeeping_url.is_empty()
        || !args.pairing_url.is_empty()
        || !args.realm_management_url.is_empty();

    if !args.api_url.is_empty() && individual_specified {
        return Err(eyre!(
            "You cannot specify both --api-url and individual URLs"
        ));
    }
    if args.api_url.is_empty() && !individual_specified && !is_update {
        return Err(eyre!(
            "You should either specify --api-url or any number of individual URLs"
        ));
    }
    if !args.housekeeping_key.is_empty() && !args.housekeeping_token.is_empty() {
        return Err(eyre!(
            "You should specify only one among --housekeeping-key and --housekeeping-token"
        ));
    }

    let mut cluster = match load_cluster_configuration(config_dir, &args.cluster_name) {
        Ok(existing) => {
            if !is_update {
                return Err(eyre!(
                    "A cluster named {} already exists. Maybe you meant to use update?",
                    args.cluster_name
                ));
            }
            existing
        }
        Err(_) => {
            if is_update {
                return Err(eyre!(
                    "Cluster {} does not exist. Maybe you meant to use create?",
                    args.cluster_name
                ));
            }
            ClusterFile::default()
        }
    };

    if !args.api_url.is_empty() {
        cluster.url = args.api_url;
    }
    if individual_specified {
        if !args.appengine_url.is_empty() {
            cluster.individual_urls.appengine = args.appengine_url;
        }
        if !args.flow_url.is_empty() {
            cluster.individual_urls.flow = args.flow_url;
        }
        if !args.housekeeping_url.is_empty() {
            cluster.individual_urls.housekeeping = args.housekeeping_url;
        }
        if !args.pairing_url.is_empty() {
            cluster.individual_urls.pairing = args.pairing_url;
        }
        if !args.realm_management_url.is_empty() {
            cluster.individual_urls.realm_management = args.realm_management_url;
        }
    }

    if !args.housekeeping_key.is_empty() {
        let bytes = fs::read(&args.housekeeping_key)
            .wrap_err_with(|| format!("failed to read {}", args.housekeeping_key))?;
        cluster.housekeeping.key = STANDARD.encode(&bytes);
        cluster.housekeeping.token.clear();
    } else if !args.housekeeping_token.is_empty() {
        cluster.housekeeping.token = args.housekeeping_token;
        cluster.housekeeping.key.clear();
    }

    save_cluster_configuration(config_dir, &args.cluster_name, &cluster, true)?;
    println!("Cluster {} saved successfully", args.cluster_name);
    Ok(())
}

fn handle_contexts(cmd: ContextsCmd, config_dir: &Path) -> eyre::Result<()> {
    match cmd.command {
        ContextsSubcommand::List => {
            let contexts = list_context_configurations(config_dir)?;
            let base = get_base_config(config_dir)?;
            let mut tw = TabWriter::new(4).discard_empty_columns(true);
            tw.row(["CONTEXT NAME", "CLUSTER", "REALM NAME"]);
            for name in contexts {
                let ctx = load_context_configuration(config_dir, &name)?;
                let display_name = if base.current_context == name {
                    format!("* {name}")
                } else {
                    name
                };
                tw.row([
                    display_name.as_str(),
                    ctx.cluster.as_str(),
                    ctx.realm.name.as_str(),
                ]);
            }
            print!("{}", tw.render());
            Ok(())
        }
        ContextsSubcommand::Show { context_name } => {
            let ctx = load_context_configuration(config_dir, &context_name)?;
            let cluster = load_cluster_configuration(config_dir, &ctx.cluster)?;
            let mut tw = TabWriter::new(4);
            tw.row(["Cluster name:", ctx.cluster.as_str()]);
            if !ctx.realm.name.is_empty() {
                tw.row(["Astarte Realm:", ctx.realm.name.as_str()]);
                let auth = if !ctx.realm.key.is_empty() {
                    "Key"
                } else if !ctx.realm.token.is_empty() {
                    "Token"
                } else {
                    "None"
                };
                tw.row(["Realm Authentication:", auth]);
            }
            if !cluster.url.is_empty() {
                tw.row(["Astarte API URL:", cluster.url.as_str()]);
            } else {
                tw.row(["Cluster API URL Type:", "individual"]);
            }
            print!("{}", tw.render());
            Ok(())
        }
        ContextsSubcommand::GetRealmKey {
            context_name,
            output,
        } => {
            let ctx = load_context_configuration(config_dir, &context_name)?;
            if ctx.realm.key.is_empty() {
                eprintln!("Context {context_name} has no Realm Key associated");
            }
            let decoded = STANDARD
                .decode(ctx.realm.key.trim())
                .wrap_err("failed to decode realm key")?;
            if output.is_empty() {
                println!("{}", String::from_utf8_lossy(&decoded));
            } else {
                fs::write(&output, &decoded)
                    .wrap_err_with(|| format!("failed to write {output}"))?;
            }
            Ok(())
        }
        ContextsSubcommand::Create(args) => perform_context_mutation(
            config_dir,
            &args.context_name,
            &args.cluster,
            &args.realm_name,
            &args.realm_private_key,
            &args.realm_token,
            args.activate,
            false,
        ),
        ContextsSubcommand::Update(args) => perform_context_mutation(
            config_dir,
            &args.context_name,
            &args.cluster,
            &args.realm_name,
            &args.realm_private_key,
            &args.realm_token,
            args.activate,
            true,
        ),
        ContextsSubcommand::Delete { context_name } => {
            load_context_configuration(config_dir, &context_name)?;
            let confirmed = ask_for_confirmation(&format!(
                "Will delete context {context_name}. Are you sure you want to continue?"
            ))
            .unwrap_or(false);
            if !confirmed {
                return Ok(());
            }
            delete_context_configuration(config_dir, &context_name)?;
            println!("Context {context_name} deleted successfully");
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn perform_context_mutation(
    config_dir: &Path,
    context_name: &str,
    cluster_name: &str,
    realm_name: &str,
    realm_private_key: &str,
    realm_token: &str,
    activate: bool,
    is_update: bool,
) -> eyre::Result<()> {
    if (!realm_private_key.is_empty() || !realm_token.is_empty())
        && realm_name.is_empty()
        && !is_update
    {
        return Err(eyre!(
            "When specifying Realm authentication credentials, you should specify --realm-name"
        ));
    }
    if !realm_private_key.is_empty() && !realm_token.is_empty() {
        return Err(eyre!(
            "You should specify only one among --realm-key and --realm-token"
        ));
    }
    if !cluster_name.is_empty() && load_cluster_configuration(config_dir, cluster_name).is_err() {
        return Err(eyre!("Cluster {cluster_name} does not exist"));
    }

    let mut ctx = match load_context_configuration(config_dir, context_name) {
        Ok(existing) => {
            if !is_update {
                return Err(eyre!(
                    "A context named {context_name} already exists. Maybe you meant to use update?"
                ));
            }
            existing
        }
        Err(_) => {
            if is_update {
                return Err(eyre!(
                    "Context {context_name} does not exist. Maybe you meant to use create?"
                ));
            }
            ContextFile::default()
        }
    };

    if !cluster_name.is_empty() {
        ctx.cluster = cluster_name.to_string();
    }
    if !realm_name.is_empty() {
        ctx.realm.name = realm_name.to_string();
    }
    if !realm_private_key.is_empty() {
        let bytes = fs::read(realm_private_key)
            .wrap_err_with(|| format!("failed to read {realm_private_key}"))?;
        ctx.realm.key = STANDARD.encode(&bytes);
        ctx.realm.token.clear();
    } else if !realm_token.is_empty() {
        ctx.realm.token = realm_token.to_string();
        ctx.realm.key.clear();
    }

    save_context_configuration(config_dir, context_name, &ctx, true)?;
    println!("Context {context_name} saved successfully");

    if activate {
        update_base_config_with_context(config_dir, context_name)?;
        println!("Context switched to {context_name}");
    }
    Ok(())
}
