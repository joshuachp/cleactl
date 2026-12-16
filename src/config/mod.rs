//! Configuration directory management, YAML file I/O, and context/cluster resolution.

pub mod base;
pub mod bundle;
pub mod cluster;
pub mod context;
pub mod yaml;

use std::fs;
use std::path::{Path, PathBuf};

use eyre::{Context, eyre};
use serde::Serialize;
use serde::de::DeserializeOwned;

use self::base::{BaseConfigFile, load_base_configuration, save_base_configuration};
use self::cluster::{
    HousekeepingConfiguration, IndividualUrlsConfiguration, list_cluster_configurations,
    load_cluster_configuration,
};
use self::context::{RealmConfiguration, load_context_configuration};
use self::yaml::{from_yaml_str, to_yaml_string};

/// Returns the platform-specific default configuration directory (`<config_dir>/astarte`).
pub fn get_default_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("astarte")
}

/// Resolves the configuration directory from CLI flag override, `ASTARTE_CONFIG_DIR`, or default.
pub fn get_config_dir(flag_override: Option<&str>) -> PathBuf {
    if let Some(dir) = flag_override.filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Ok(env_dir) = std::env::var("ASTARTE_CONFIG_DIR")
        && !env_dir.is_empty()
    {
        return PathBuf::from(env_dir);
    }
    get_default_config_dir()
}

pub fn clusters_dir_from_config_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("clusters")
}

pub fn contexts_dir_from_config_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("contexts")
}

/// Ensures `<config_dir>`, `<config_dir>/clusters`, and `<config_dir>/contexts` exist.
pub fn ensure_config_directory_structure(config_dir: &Path) -> eyre::Result<()> {
    for dir in [
        config_dir.to_path_buf(),
        clusters_dir_from_config_dir(config_dir),
        contexts_dir_from_config_dir(config_dir),
    ] {
        if !dir.exists() {
            fs::create_dir_all(&dir)
                .wrap_err_with(|| format!("failed to create directory {}", dir.display()))?;
        }
    }
    Ok(())
}

/// Lists all `.yaml`/`.yml` basenames inside `dir`, creating `dir` if it does not exist.
pub fn list_yaml_names(dir: &Path) -> eyre::Result<Vec<String>> {
    if !dir.exists() {
        fs::create_dir_all(dir)
            .wrap_err_with(|| format!("failed to create directory {}", dir.display()))?;
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).wrap_err_with(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if let Some(stem) = name
            .strip_suffix(".yaml")
            .or_else(|| name.strip_suffix(".yml"))
        {
            names.push(stem.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// Finds `<dir>/<name>.yaml` or `<dir>/<name>.yml`.
pub fn get_yaml_filename(dir: &Path, name: &str) -> eyre::Result<PathBuf> {
    let yaml_path = dir.join(format!("{name}.yaml"));
    if yaml_path.exists() {
        return Ok(yaml_path);
    }
    let yml_path = dir.join(format!("{name}.yml"));
    if yml_path.exists() {
        return Ok(yml_path);
    }
    Err(eyre!(
        "configuration file '{name}.yaml' not found in {}",
        dir.display()
    ))
}

/// Loads and deserializes `<dir>/<name>.yaml` (or `.yml`).
pub fn load_yaml_file<T: DeserializeOwned>(dir: &Path, name: &str) -> eyre::Result<T> {
    let path = get_yaml_filename(dir, name)?;
    let content =
        fs::read_to_string(&path).wrap_err_with(|| format!("failed to read {}", path.display()))?;
    from_yaml_str(&content).wrap_err_with(|| format!("failed to parse {}", path.display()))
}

/// Serializes and saves `<dir>/<name>.yaml`.
pub fn save_yaml_file<T: Serialize>(
    dir: &Path,
    name: &str,
    value: &T,
    overwrite: bool,
) -> eyre::Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)
            .wrap_err_with(|| format!("failed to create directory {}", dir.display()))?;
    }
    let path = dir.join(format!("{name}.yaml"));
    if !overwrite && path.exists() {
        return Ok(());
    }
    let yaml = to_yaml_string(value)?;
    fs::write(&path, yaml).wrap_err_with(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

/// Deletes `<dir>/<name>.yaml` (or `.yml`).
pub fn delete_yaml_file(dir: &Path, name: &str) -> eyre::Result<()> {
    let path = get_yaml_filename(dir, name)?;
    fs::remove_file(&path).wrap_err_with(|| format!("failed to delete {}", path.display()))?;
    Ok(())
}

/// Loads `astartectl.yaml` or creates an empty one with a warning on stderr if missing.
pub fn get_base_config(config_dir: &Path) -> eyre::Result<BaseConfigFile> {
    match load_base_configuration(config_dir) {
        Ok(cfg) => Ok(cfg),
        Err(err) => {
            eprintln!(
                "warn: Could not load configuration file: {err}. Will proceed creating a new one"
            );
            let cfg = BaseConfigFile::default();
            save_base_configuration(config_dir, &cfg)?;
            Ok(cfg)
        }
    }
}

/// Updates `astartectl.yaml` with `context` (creating the file if missing).
pub fn update_base_config_with_context(
    config_dir: &Path,
    context_name: &str,
) -> eyre::Result<BaseConfigFile> {
    let mut cfg = match load_base_configuration(config_dir) {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "warn: Could not load configuration file: {err}. Will proceed creating a new one"
            );
            BaseConfigFile::default()
        }
    };
    cfg.current_context = context_name.to_string();
    save_base_configuration(config_dir, &cfg)?;
    Ok(cfg)
}

/// Global CLI overrides passed from the root command.
#[derive(Debug, Clone, Default)]
pub struct GlobalOverrides {
    pub config_dir: Option<String>,
    pub context: Option<String>,
    pub astarte_url: Option<String>,
    pub token: Option<String>,
    pub ignore_ssl_errors: bool,
}

/// Resolved configuration combining CLI flags, environment variables, and active context/cluster YAML.
#[derive(Debug, Clone, Default)]
pub struct ResolvedConfig {
    pub config_dir: PathBuf,
    pub current_context: String,
    pub cluster_name: String,
    pub url: String,
    pub token: String,
    pub ignore_ssl_errors: bool,
    pub individual_urls: IndividualUrlsConfiguration,
    pub realm: RealmConfiguration,
    pub realm_key_file: String,
    pub housekeeping: HousekeepingConfiguration,
    pub housekeeping_key_file: String,
}

impl ResolvedConfig {
    /// Loads active context & cluster configuration and merges environment variables and global CLI flags.
    pub fn load(globals: &GlobalOverrides) -> Self {
        let config_dir = get_config_dir(globals.config_dir.as_deref());
        let mut resolved = Self {
            config_dir: config_dir.clone(),
            ..Self::default()
        };

        // Load from disk if config dir exists; missing config is non-fatal when CLI flags are used.
        if config_dir.exists() {
            let base = load_base_configuration(&config_dir).ok();
            let env_ctx = std::env::var("ASTARTE_CONTEXT")
                .ok()
                .filter(|s| !s.is_empty());
            let ctx_name = globals
                .context
                .clone()
                .filter(|s| !s.is_empty())
                .or(env_ctx)
                .or_else(|| base.map(|b| b.current_context))
                .unwrap_or_default();

            if !ctx_name.is_empty() {
                resolved.current_context = ctx_name.clone();
                match load_context_configuration(&config_dir, &ctx_name) {
                    Ok(ctx) => {
                        resolved.cluster_name = ctx.cluster.clone();
                        resolved.realm = ctx.realm;
                        if !ctx.cluster.is_empty() {
                            match load_cluster_configuration(&config_dir, &ctx.cluster) {
                                Ok(cluster) => {
                                    resolved.url = cluster.url;
                                    resolved.housekeeping = cluster.housekeeping;
                                    resolved.individual_urls = cluster.individual_urls;
                                }
                                Err(err) => {
                                    if globals.context.is_some() {
                                        eprintln!("warn: Error while loading configuration: {err}");
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        if globals.context.is_some() {
                            eprintln!("warn: Error while loading configuration: {err}");
                        }
                    }
                }
            }
        }

        // Environment variable layer (ASTARTECTL_*)
        apply_env("ASTARTECTL_URL", &mut resolved.url);
        apply_env("ASTARTECTL_TOKEN", &mut resolved.token);
        apply_env("ASTARTECTL_REALM_NAME", &mut resolved.realm.name);
        apply_env("ASTARTECTL_REALM_KEY", &mut resolved.realm.key);
        apply_env("ASTARTECTL_REALM_KEY_FILE", &mut resolved.realm_key_file);
        apply_env(
            "ASTARTECTL_HOUSEKEEPING_KEY",
            &mut resolved.housekeeping.key,
        );
        apply_env(
            "ASTARTECTL_HOUSEKEEPING_KEY_FILE",
            &mut resolved.housekeeping_key_file,
        );
        apply_env(
            "ASTARTECTL_INDIVIDUAL_URLS_APPENGINE",
            &mut resolved.individual_urls.appengine,
        );
        apply_env(
            "ASTARTECTL_INDIVIDUAL_URLS_FLOW",
            &mut resolved.individual_urls.flow,
        );
        apply_env(
            "ASTARTECTL_INDIVIDUAL_URLS_HOUSEKEEPING",
            &mut resolved.individual_urls.housekeeping,
        );
        apply_env(
            "ASTARTECTL_INDIVIDUAL_URLS_PAIRING",
            &mut resolved.individual_urls.pairing,
        );
        apply_env(
            "ASTARTECTL_INDIVIDUAL_URLS_REALM_MANAGEMENT",
            &mut resolved.individual_urls.realm_management,
        );
        if let Ok(v) = std::env::var("ASTARTECTL_IGNORE_SSL_ERRORS")
            && let Ok(b) = v.parse::<bool>()
        {
            resolved.ignore_ssl_errors = b;
        }

        // Global CLI flag overrides (highest precedence)
        if let Some(url) = globals.astarte_url.as_deref().filter(|s| !s.is_empty()) {
            resolved.url = url.to_string();
        }
        if let Some(token) = globals.token.as_deref().filter(|s| !s.is_empty()) {
            resolved.token = token.to_string();
        }
        if globals.ignore_ssl_errors {
            resolved.ignore_ssl_errors = true;
        }

        resolved
    }
}

fn apply_env(var: &str, target: &mut String) {
    if let Ok(val) = std::env::var(var)
        && !val.is_empty()
    {
        *target = val;
    }
}

/// Checks if any cluster configuration in `config_dir` matches the active URLs, returning its name.
pub fn find_matching_cluster(
    config_dir: &Path,
    housekeeping_url: &str,
    base_url: &str,
) -> Option<String> {
    let clusters = list_cluster_configurations(config_dir).ok()?;
    for name in clusters {
        if let Ok(cluster) = load_cluster_configuration(config_dir, &name) {
            if !housekeeping_url.is_empty()
                && cluster.individual_urls.housekeeping == housekeeping_url
            {
                return Some(name);
            }
            if !base_url.is_empty() && cluster.url == base_url {
                return Some(name);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::bundle::{create_bundle_from_directory, load_bundle_to_directory};
    use crate::config::cluster::{ClusterFile, save_cluster_configuration};
    use crate::config::context::{ContextFile, save_context_configuration};
    use tempfile::TempDir;

    #[test]
    fn test_config_lifecycle_and_bundle() {
        let dir = TempDir::new().unwrap();
        let cfg_dir = dir.path();

        let cluster = ClusterFile {
            url: "https://api.astarte.example.com".into(),
            housekeeping: HousekeepingConfiguration {
                key: "Zm9v".into(),
                token: String::new(),
            },
            individual_urls: IndividualUrlsConfiguration::default(),
        };
        save_cluster_configuration(cfg_dir, "prod", &cluster, true).unwrap();

        let ctx = ContextFile {
            cluster: "prod".into(),
            realm: RealmConfiguration {
                name: "test".into(),
                key: "YmFy".into(),
                token: String::new(),
            },
        };
        save_context_configuration(cfg_dir, "prod-test", &ctx, true).unwrap();
        update_base_config_with_context(cfg_dir, "prod-test").unwrap();

        let resolved = ResolvedConfig::load(&GlobalOverrides {
            config_dir: Some(cfg_dir.to_string_lossy().into_owned()),
            ..Default::default()
        });
        assert_eq!(resolved.url, "https://api.astarte.example.com");
        assert_eq!(resolved.realm.name, "test");
        assert_eq!(resolved.realm.key, "YmFy");
        assert_eq!(resolved.housekeeping.key, "Zm9v");

        let bundle = create_bundle_from_directory(cfg_dir, &[], &[]).unwrap();
        assert_eq!(bundle.clusters.len(), 1);
        assert_eq!(bundle.contexts.len(), 1);

        let dir2 = TempDir::new().unwrap();
        load_bundle_to_directory(&bundle, dir2.path(), &[], &[], false).unwrap();
        let loaded_ctx = load_context_configuration(dir2.path(), "prod-test").unwrap();
        assert_eq!(loaded_ctx, ctx);
    }
}
