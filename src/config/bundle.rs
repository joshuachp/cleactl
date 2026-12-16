//! Configuration bundle import/export (`astartectl config import` / `export`).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::base::{BaseConfigFile, load_base_configuration, save_base_configuration};
use super::cluster::{
    ClusterFile, list_cluster_configurations, load_cluster_configuration,
    save_cluster_configuration,
};
use super::context::{
    ContextFile, list_context_configurations, load_context_configuration,
    save_context_configuration,
};
use super::ensure_config_directory_structure;

/// Portable JSON/YAML bundle containing base config, clusters, and contexts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    #[serde(rename = "config")]
    pub base_config: BaseConfigFile,
    #[serde(default)]
    pub clusters: BTreeMap<String, ClusterFile>,
    #[serde(default)]
    pub contexts: BTreeMap<String, ContextFile>,
}

/// Builds a [`Bundle`] from `config_dir`, optionally filtered by `clusters` and `contexts`.
pub fn create_bundle_from_directory(
    config_dir: &Path,
    clusters: &[String],
    contexts: &[String],
) -> eyre::Result<Bundle> {
    let mut bundle = Bundle::default();

    let Ok(base_cfg) = load_base_configuration(config_dir) else {
        return Ok(bundle);
    };
    bundle.base_config = base_cfg;

    let Ok(available_clusters) = list_cluster_configurations(config_dir) else {
        return Ok(bundle);
    };
    for c in available_clusters {
        if !clusters.is_empty() && !clusters.contains(&c) {
            continue;
        }
        let cfg = load_cluster_configuration(config_dir, &c)?;
        bundle.clusters.insert(c, cfg);
    }

    let Ok(available_contexts) = list_context_configurations(config_dir) else {
        return Ok(bundle);
    };
    for c in available_contexts {
        if !contexts.is_empty() && !contexts.contains(&c) {
            continue;
        }
        let cfg = load_context_configuration(config_dir, &c)?;
        bundle.contexts.insert(c, cfg);
    }

    Ok(bundle)
}

/// Writes a [`Bundle`] into `config_dir`, optionally filtering and controlling overwrite.
pub fn load_bundle_to_directory(
    bundle: &Bundle,
    config_dir: &Path,
    clusters: &[String],
    contexts: &[String],
    overwrite: bool,
) -> eyre::Result<()> {
    ensure_config_directory_structure(config_dir)?;

    for (name, cfg) in &bundle.clusters {
        if !clusters.is_empty() && !clusters.contains(name) {
            continue;
        }
        save_cluster_configuration(config_dir, name, cfg, overwrite)?;
    }

    for (name, cfg) in &bundle.contexts {
        if !contexts.is_empty() && !contexts.contains(name) {
            continue;
        }
        save_context_configuration(config_dir, name, cfg, overwrite)?;
    }

    save_base_configuration(config_dir, &bundle.base_config)?;

    Ok(())
}
