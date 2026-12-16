//! `cleactl cluster` subcommands (`cluster instances migrate api v2alpha1`).

pub mod kube;
pub mod migration;

use std::fs;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use eyre::{Context, eyre};
use serde_json::Value;

use crate::config::yaml::parse_yaml_to_json;

use self::kube::{KubeClient, resolve_kubeconfig_path};
use self::migration::dump_resource_to_yaml_file;
use self::migration::v1alpha3_to_v2alpha1::run_conversion;

#[derive(Debug, Args)]
#[command(about = "Interact with a remote Astarte Cluster")]
pub struct ClusterCmd {
    /// Absolute path to the kubeconfig file
    #[arg(short = 'k', long = "kubeconfig", global = true, default_value = "")]
    pub kubeconfig: String,
    #[command(subcommand)]
    pub command: ClusterSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ClusterSubcommand {
    /// Interact with an Astarte Instance on a remote Astarte Cluster
    #[command(alias = "instance")]
    Instances(InstancesCmd),
}

#[derive(Debug, Args)]
pub struct InstancesCmd {
    /// Namespace of the Astarte resource. Defaults to 'astarte'
    #[arg(short = 'n', long = "namespace", default_value = "astarte")]
    pub namespace: String,
    #[command(subcommand)]
    pub command: InstancesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum InstancesSubcommand {
    /// Interact with your Astarte instance for performing migration tasks
    Migrate(MigrateCmd),
}

#[derive(Debug, Args)]
pub struct MigrateCmd {
    #[command(subcommand)]
    pub command: MigrateSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum MigrateSubcommand {
    /// Migrate Astarte API from one version to another
    Api(MigrateApiCmd),
}

#[derive(Debug, Args)]
pub struct MigrateApiCmd {
    #[command(subcommand)]
    pub command: MigrateApiSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum MigrateApiSubcommand {
    /// Migrate Astarte CRs to v2alpha1
    V2alpha1(MigrateV2Alpha1Args),
}

#[derive(Debug, Args)]
pub struct MigrateV2Alpha1Args {
    /// If true, backs up the original CR before migration
    #[arg(long = "backup-original-cr", default_value_t = true, action = clap::ArgAction::Set)]
    pub backup_original_cr: bool,
    /// If set, reads the Astarte CR from the given file instead of connecting to the cluster
    #[arg(long = "convert-from-file", default_value = "")]
    pub convert_from_file: String,
    /// The namespace in which to look for Astarte instances
    #[arg(long = "namespace", default_value = "default")]
    pub namespace: String,
    /// Skip interactive prompts and use placeholder/default values for missing fields
    #[arg(long = "non-interactive", default_value_t = false)]
    pub non_interactive: bool,
    /// Directory to save migrated CRs
    #[arg(long = "output-dir", default_value = "")]
    pub output_dir: String,
}

pub async fn handle_cluster(cmd: ClusterCmd) -> eyre::Result<()> {
    let kubeconfig_flag = cmd.kubeconfig;
    match cmd.command {
        ClusterSubcommand::Instances(inst) => match inst.command {
            InstancesSubcommand::Migrate(mig) => match mig.command {
                MigrateSubcommand::Api(api) => match api.command {
                    MigrateApiSubcommand::V2alpha1(args) => {
                        handle_migrate_v2alpha1(&kubeconfig_flag, args).await
                    }
                },
            },
        },
    }
}

async fn handle_migrate_v2alpha1(
    kubeconfig_flag: &str,
    args: MigrateV2Alpha1Args,
) -> eyre::Result<()> {
    println!("Astarte instances CR will be converted from v1alpha3 to v2alpha1");

    let home_dir = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
    let output_dir = if args.output_dir.is_empty() {
        home_dir.join("astartectl").join("cr-migration")
    } else {
        PathBuf::from(&args.output_dir)
    };

    if !args.convert_from_file.is_empty() {
        return migrate_from_file(
            Path::new(&args.convert_from_file),
            &output_dir,
            args.non_interactive,
        );
    }

    let kc_path = resolve_kubeconfig_path(kubeconfig_flag)?;
    let kube = KubeClient::from_kubeconfig(&kc_path).await?;
    let items = kube.list_astarte_v1alpha3(&args.namespace).await?;
    if items.is_empty() {
        return Err(eyre!(
            "no Astarte instances of version v1alpha3 found in the cluster. Nothing to do here"
        ));
    }

    println!(
        "Found {} Astarte v1alpha3 instance(s) in namespace {}",
        items.len(),
        args.namespace
    );

    for item in items {
        let name = item
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("unnamed-astarte");
        let ns = item
            .get("metadata")
            .and_then(|m| m.get("namespace"))
            .and_then(Value::as_str)
            .unwrap_or(&args.namespace);
        let rv = item
            .get("metadata")
            .and_then(|m| m.get("resourceVersion"))
            .and_then(Value::as_str)
            .unwrap_or("0");

        if args.backup_original_cr {
            let backup_dir = home_dir.join("astartectl").join("cr-backups").join(ns);
            fs::create_dir_all(&backup_dir)?;
            let backup_path = backup_dir.join(format!("{name}-backup-{rv}.yaml"));
            dump_resource_to_yaml_file(&item, &backup_path)?;
        }

        let converted = run_conversion(&item, args.non_interactive)?;
        let out_ns_dir = output_dir.join("v2alpha1").join(ns);
        fs::create_dir_all(&out_ns_dir)?;
        let out_path = out_ns_dir.join(format!("{name}-v2alpha1.yaml"));
        dump_resource_to_yaml_file(&converted, &out_path)?;
        println!("Migrated CR saved to {}", out_path.display());
    }

    Ok(())
}

pub fn migrate_from_file(
    file_path: &Path,
    output_dir: &Path,
    non_interactive: bool,
) -> eyre::Result<()> {
    let raw = fs::read_to_string(file_path)
        .wrap_err_with(|| format!("failed to read CR file {}", file_path.display()))?;
    let obj = parse_yaml_to_json(&raw)?;
    let name = obj
        .get("metadata")
        .and_then(|m| m.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("unnamed-astarte")
        .to_string();

    let converted = run_conversion(&obj, non_interactive)?;
    let out_dir = output_dir.join("v2alpha1").join("cr-from-file");
    fs::create_dir_all(&out_dir)?;
    let out_path = out_dir.join(format!("{name}-v2alpha1.yaml"));
    dump_resource_to_yaml_file(&converted, &out_path)?;
    println!("Migrated CR saved to {}", out_path.display());
    Ok(())
}
