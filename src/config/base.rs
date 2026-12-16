//! Base configuration (`astartectl.yaml`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{load_yaml_file, save_yaml_file};

pub const BASE_CONFIG_NAME: &str = "astartectl";

/// Root configuration file (`astartectl.yaml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseConfigFile {
    #[serde(rename = "context", default)]
    pub current_context: String,
}

/// Loads `astartectl.yaml` (or `.yml`, `.toml`, `.json`) from `config_dir`.
pub fn load_base_configuration(config_dir: &Path) -> eyre::Result<BaseConfigFile> {
    if let Ok(cfg) = load_yaml_file(config_dir, BASE_CONFIG_NAME) {
        return Ok(cfg);
    }
    let toml_path = config_dir.join(format!("{BASE_CONFIG_NAME}.toml"));
    if toml_path.exists() {
        let content = std::fs::read_to_string(&toml_path)?;
        return Ok(toml::from_str(&content)?);
    }
    let prefix = config_dir.join(BASE_CONFIG_NAME);
    let built = ::config::Config::builder()
        .add_source(::config::File::with_name(&prefix.to_string_lossy()).required(true))
        .build()?;
    Ok(built.try_deserialize()?)
}

/// Saves `astartectl.yaml` to `config_dir`.
pub fn save_base_configuration(config_dir: &Path, cfg: &BaseConfigFile) -> eyre::Result<()> {
    save_yaml_file(config_dir, BASE_CONFIG_NAME, cfg, true)
}
