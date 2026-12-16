//! Cluster configuration (`clusters/<cluster>.yaml`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{
    clusters_dir_from_config_dir, delete_yaml_file, list_yaml_names, load_yaml_file, save_yaml_file,
};

/// Individual per-service API URLs for a cluster.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndividualUrlsConfiguration {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub appengine: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flow: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub housekeeping: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pairing: String,
    #[serde(
        rename = "realm-management",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub realm_management: String,
}

impl IndividualUrlsConfiguration {
    pub fn is_empty(&self) -> bool {
        self.appengine.is_empty()
            && self.flow.is_empty()
            && self.housekeeping.is_empty()
            && self.pairing.is_empty()
            && self.realm_management.is_empty()
    }
}

/// Housekeeping credentials stored in a cluster configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HousekeepingConfiguration {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl HousekeepingConfiguration {
    pub fn is_empty(&self) -> bool {
        self.key.is_empty() && self.token.is_empty()
    }
}

/// Cluster entry (`clusters/<name>.yaml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterFile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "HousekeepingConfiguration::is_empty")]
    pub housekeeping: HousekeepingConfiguration,
    #[serde(
        rename = "individual-urls",
        default,
        skip_serializing_if = "IndividualUrlsConfiguration::is_empty"
    )]
    pub individual_urls: IndividualUrlsConfiguration,
}

/// Lists all cluster configuration names in `<config_dir>/clusters`.
pub fn list_cluster_configurations(config_dir: &Path) -> eyre::Result<Vec<String>> {
    list_yaml_names(&clusters_dir_from_config_dir(config_dir))
}

/// Loads a cluster configuration by name.
pub fn load_cluster_configuration(
    config_dir: &Path,
    cluster_name: &str,
) -> eyre::Result<ClusterFile> {
    load_yaml_file(&clusters_dir_from_config_dir(config_dir), cluster_name)
}

/// Saves a cluster configuration by name.
pub fn save_cluster_configuration(
    config_dir: &Path,
    cluster_name: &str,
    cfg: &ClusterFile,
    overwrite: bool,
) -> eyre::Result<()> {
    save_yaml_file(
        &clusters_dir_from_config_dir(config_dir),
        cluster_name,
        cfg,
        overwrite,
    )
}

/// Deletes a cluster configuration by name.
pub fn delete_cluster_configuration(config_dir: &Path, cluster_name: &str) -> eyre::Result<()> {
    delete_yaml_file(&clusters_dir_from_config_dir(config_dir), cluster_name)
}
