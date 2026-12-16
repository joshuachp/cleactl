//! Context configuration (`contexts/<context>.yaml`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{
    contexts_dir_from_config_dir, delete_yaml_file, list_yaml_names, load_yaml_file, save_yaml_file,
};

/// Realm details stored inside a context configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealmConfiguration {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl RealmConfiguration {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.key.is_empty() && self.token.is_empty()
    }
}

/// Context entry (`contexts/<name>.yaml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextFile {
    #[serde(default)]
    pub cluster: String,
    #[serde(default, skip_serializing_if = "RealmConfiguration::is_empty")]
    pub realm: RealmConfiguration,
}

/// Lists all context configuration names in `<config_dir>/contexts`.
pub fn list_context_configurations(config_dir: &Path) -> eyre::Result<Vec<String>> {
    list_yaml_names(&contexts_dir_from_config_dir(config_dir))
}

/// Loads a context configuration by name.
pub fn load_context_configuration(
    config_dir: &Path,
    context_name: &str,
) -> eyre::Result<ContextFile> {
    load_yaml_file(&contexts_dir_from_config_dir(config_dir), context_name)
}

/// Saves a context configuration by name.
pub fn save_context_configuration(
    config_dir: &Path,
    context_name: &str,
    cfg: &ContextFile,
    overwrite: bool,
) -> eyre::Result<()> {
    save_yaml_file(
        &contexts_dir_from_config_dir(config_dir),
        context_name,
        cfg,
        overwrite,
    )
}

/// Deletes a context configuration by name.
pub fn delete_context_configuration(config_dir: &Path, context_name: &str) -> eyre::Result<()> {
    delete_yaml_file(&contexts_dir_from_config_dir(config_dir), context_name)
}
