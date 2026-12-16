//! Git-style external subcommand discovery, validation, and execution (`cleactl-<name>`).

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fmt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use eyre::{Context, eyre};

use crate::config::GlobalOverrides;

/// Executable filename prefix for external subcommands (`cleactl-`).
pub const EXTERNAL_PREFIX: &str = concat!(env!("CARGO_PKG_NAME"), "-");

/// Returned when an external subcommand runs and exits with a non-zero status code.
///
/// The CLI entry point downcasts this error to propagate the child's exit code silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalCommandExitError {
    pub code: i32,
}

impl fmt::Display for ExternalCommandExitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "external subcommand exited with status {}", self.code)
    }
}

impl std::error::Error for ExternalCommandExitError {}

/// Metadata about a discovered external subcommand executable on `$PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSubcommand {
    pub name: String,
    pub path: PathBuf,
}

/// Validates that a subcommand name cannot traverse paths or escape `$PATH` lookup.
pub fn validate_subcommand_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(windows)]
fn windows_path_exts() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    raw.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Searches `$PATH` for an executable named `cleactl-<subcommand>`.
pub fn find_external_subcommand(subcommand: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    find_external_subcommand_in_paths(subcommand, std::env::split_paths(&path_var))
}

/// Searches the given directories in order for an executable named `cleactl-<subcommand>`.
pub fn find_external_subcommand_in_paths<I>(subcommand: &str, dirs: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    if !validate_subcommand_name(subcommand) {
        return None;
    }
    let bin_name = format!("{EXTERNAL_PREFIX}{subcommand}");

    for dir in dirs {
        #[cfg(not(windows))]
        {
            let candidate = dir.join(&bin_name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
        #[cfg(windows)]
        {
            for ext in windows_path_exts() {
                let candidate = dir.join(format!("{bin_name}{ext}"));
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
            let candidate = dir.join(&bin_name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Discovers all `cleactl-*` executables in `$PATH`, excluding names shadowed by built-ins.
pub fn discover_external_subcommands(builtin_names: &HashSet<String>) -> Vec<ExternalSubcommand> {
    let Some(path_var) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    discover_external_subcommands_in_paths(std::env::split_paths(&path_var), builtin_names)
}

/// Discovers all `cleactl-*` executables across `dirs`, keeping the first occurrence per name
/// and returning entries sorted alphabetically by subcommand name.
pub fn discover_external_subcommands_in_paths<I>(
    dirs: I,
    builtin_names: &HashSet<String>,
) -> Vec<ExternalSubcommand>
where
    I: IntoIterator<Item = PathBuf>,
{
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    #[cfg(windows)]
    let path_exts: Vec<String> = windows_path_exts()
        .into_iter()
        .map(|ext| ext.to_ascii_lowercase())
        .collect();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let Some(raw_subcmd) = name_str.strip_prefix(EXTERNAL_PREFIX) else {
                continue;
            };

            #[cfg(windows)]
            let Some(subcmd_name) = strip_windows_pathext(raw_subcmd, &path_exts) else {
                continue;
            };
            #[cfg(not(windows))]
            let subcmd_name = raw_subcmd;

            if !validate_subcommand_name(subcmd_name) || builtin_names.contains(subcmd_name) {
                continue;
            }

            let path = entry.path();
            if !is_executable(&path) {
                continue;
            }

            found.entry(subcmd_name.to_string()).or_insert(path);
        }
    }

    found
        .into_iter()
        .map(|(name, path)| ExternalSubcommand { name, path })
        .collect()
}

#[cfg(windows)]
fn strip_windows_pathext<'a>(name: &'a str, lower_exts: &[String]) -> Option<&'a str> {
    let lower = name.to_ascii_lowercase();
    for ext in lower_exts {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return Some(&name[..name.len() - ext.len()]);
        }
    }
    None
}

/// Constructs a `Command` for executing an external subcommand with inherited stdio,
/// verbatim arguments, and explicitly set global overrides exported as environment variables.
pub fn build_external_command(
    executable: &Path,
    args: &[OsString],
    globals: &GlobalOverrides,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(executable);
    cmd.args(args);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    if let Some(dir) = globals.config_dir.as_deref().filter(|s| !s.is_empty()) {
        cmd.env("ASTARTE_CONFIG_DIR", dir);
    }
    if let Some(ctx) = globals.context.as_deref().filter(|s| !s.is_empty()) {
        cmd.env("ASTARTE_CONTEXT", ctx);
    }
    if let Some(url) = globals.astarte_url.as_deref().filter(|s| !s.is_empty()) {
        cmd.env("ASTARTECTL_URL", url);
    }
    if let Some(tok) = globals.token.as_deref().filter(|s| !s.is_empty()) {
        cmd.env("ASTARTECTL_TOKEN", tok);
    }
    if globals.ignore_ssl_errors {
        cmd.env("ASTARTECTL_IGNORE_SSL_ERRORS", "true");
    }

    cmd
}

/// Resolves and runs a git-style external subcommand (`args[0]` -> `cleactl-<name>`).
pub async fn handle_external(args: Vec<OsString>, globals: &GlobalOverrides) -> eyre::Result<()> {
    let Some((subcmd_os, sub_args)) = args.split_first() else {
        return Err(eyre!("missing subcommand"));
    };
    let subcmd = subcmd_os
        .to_str()
        .ok_or_else(|| eyre!("subcommand name is not valid UTF-8"))?;

    if !validate_subcommand_name(subcmd) {
        return Err(eyre!("invalid subcommand name '{subcmd}'"));
    }

    let Some(executable) = find_external_subcommand(subcmd) else {
        return Err(eyre!(
            "unrecognized subcommand '{subcmd}' (no executable '{EXTERNAL_PREFIX}{subcmd}' found in PATH). Run 'cleactl utils list-commands' to see available commands."
        ));
    };

    let cmd = build_external_command(&executable, sub_args, globals);
    let status = tokio::process::Command::from(cmd)
        .status()
        .await
        .wrap_err_with(|| format!("failed to execute '{}'", executable.display()))?;

    if status.success() {
        return Ok(());
    }

    #[cfg(unix)]
    let code = status
        .code()
        .or_else(|| status.signal().map(|sig| 128 + sig))
        .unwrap_or(1);
    #[cfg(not(unix))]
    let code = status.code().unwrap_or(1);

    Err(ExternalCommandExitError { code }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    fn write_file_with_mode(dir: &Path, name: &str, mode: u32) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        let _ = mode;
        path
    }

    #[test]
    fn test_validate_subcommand_name() {
        assert!(validate_subcommand_name("kubernetes"));
        assert!(validate_subcommand_name("foo-bar"));
        assert!(validate_subcommand_name("k8s_1"));

        assert!(!validate_subcommand_name(""));
        assert!(!validate_subcommand_name("."));
        assert!(!validate_subcommand_name(".."));
        assert!(!validate_subcommand_name("a/b"));
        assert!(!validate_subcommand_name(r"a\b"));
        assert!(!validate_subcommand_name("../sh"));
        assert!(!validate_subcommand_name("a\0b"));
    }

    #[test]
    fn test_find_external_subcommand_in_paths() {
        let d1 = TempDir::new().unwrap();
        let d2 = TempDir::new().unwrap();

        // Non-executable file and directory in d1 must be skipped.
        write_file_with_mode(d1.path(), "cleactl-noexec", 0o644);
        fs::create_dir(d1.path().join("cleactl-dir")).unwrap();

        let k8s_d1 = write_file_with_mode(d1.path(), "cleactl-kubernetes", 0o755);
        let _k8s_d2 = write_file_with_mode(d2.path(), "cleactl-kubernetes", 0o755);
        let other_d2 = write_file_with_mode(d2.path(), "cleactl-other", 0o755);

        #[cfg(unix)]
        {
            let target = write_file_with_mode(d2.path(), "real-plugin", 0o755);
            let link = d1.path().join("cleactl-linked");
            symlink(&target, &link).unwrap();
            assert_eq!(
                find_external_subcommand_in_paths(
                    "linked",
                    [d1.path().to_path_buf(), d2.path().to_path_buf()]
                ),
                Some(link)
            );
        }

        let dirs = [d1.path().to_path_buf(), d2.path().to_path_buf()];
        // First $PATH dir wins
        assert_eq!(
            find_external_subcommand_in_paths("kubernetes", dirs.clone()),
            Some(k8s_d1)
        );
        assert_eq!(
            find_external_subcommand_in_paths("other", dirs.clone()),
            Some(other_d2)
        );
        #[cfg(unix)]
        assert_eq!(
            find_external_subcommand_in_paths("noexec", dirs.clone()),
            None
        );
        assert_eq!(find_external_subcommand_in_paths("dir", dirs.clone()), None);
        assert_eq!(find_external_subcommand_in_paths("../sh", dirs), None);
    }

    #[test]
    fn test_discover_external_subcommands_in_paths() {
        let d1 = TempDir::new().unwrap();
        let d2 = TempDir::new().unwrap();

        let k8s_d1 = write_file_with_mode(d1.path(), "cleactl-kubernetes", 0o755);
        write_file_with_mode(d1.path(), "cleactl-", 0o755);
        write_file_with_mode(d1.path(), "cleactl-version", 0o755);
        write_file_with_mode(d1.path(), "unrelated-bin", 0o755);
        #[cfg(unix)]
        write_file_with_mode(d1.path(), "cleactl-not-exec", 0o644);

        let alpha_d2 = write_file_with_mode(d2.path(), "cleactl-alpha", 0o755);
        let _k8s_d2 = write_file_with_mode(d2.path(), "cleactl-kubernetes", 0o755);

        let builtins: HashSet<String> = ["version".to_string(), "utils".to_string()]
            .into_iter()
            .collect();

        let missing = d1.path().join("does-not-exist");
        let discovered = discover_external_subcommands_in_paths(
            [missing, d1.path().to_path_buf(), d2.path().to_path_buf()],
            &builtins,
        );

        assert_eq!(
            discovered,
            vec![
                ExternalSubcommand {
                    name: "alpha".to_string(),
                    path: alpha_d2,
                },
                ExternalSubcommand {
                    name: "kubernetes".to_string(),
                    path: k8s_d1,
                },
            ]
        );
    }

    #[test]
    fn test_build_external_command_env_forwarding() {
        let args = vec![
            OsString::from("get"),
            OsString::from("pods"),
            OsString::from("--help"),
        ];

        // Default overrides: no env vars added.
        let cmd_default = build_external_command(
            Path::new("/usr/bin/cleactl-kubernetes"),
            &args,
            &GlobalOverrides::default(),
        );
        let passed_args: Vec<&std::ffi::OsStr> = cmd_default.get_args().collect();
        assert_eq!(
            passed_args,
            vec![
                std::ffi::OsStr::new("get"),
                std::ffi::OsStr::new("pods"),
                std::ffi::OsStr::new("--help"),
            ]
        );
        assert_eq!(cmd_default.get_envs().count(), 0);

        // Explicit overrides: all 5 env vars exported.
        let globals = GlobalOverrides {
            config_dir: Some("/tmp/cfg".to_string()),
            context: Some("prod".to_string()),
            astarte_url: Some("https://api.example.com".to_string()),
            token: Some("secret-tok".to_string()),
            ignore_ssl_errors: true,
        };
        let cmd_full =
            build_external_command(Path::new("/usr/bin/cleactl-kubernetes"), &args, &globals);
        let envs: HashMap<String, String> = cmd_full
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_str()?.to_string(),
                    v.and_then(|val| val.to_str())?.to_string(),
                ))
            })
            .collect();

        assert_eq!(
            envs.get("ASTARTE_CONFIG_DIR").map(String::as_str),
            Some("/tmp/cfg")
        );
        assert_eq!(
            envs.get("ASTARTE_CONTEXT").map(String::as_str),
            Some("prod")
        );
        assert_eq!(
            envs.get("ASTARTECTL_URL").map(String::as_str),
            Some("https://api.example.com")
        );
        assert_eq!(
            envs.get("ASTARTECTL_TOKEN").map(String::as_str),
            Some("secret-tok")
        );
        assert_eq!(
            envs.get("ASTARTECTL_IGNORE_SSL_ERRORS").map(String::as_str),
            Some("true")
        );
        assert_eq!(envs.len(), 5);
    }
}
