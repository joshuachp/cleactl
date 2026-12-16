//! `cleactl utils` subcommands (`gen-keypair`, `gen-jwt`, `show-jwt-claims`, `device-id`,
//! `interfaces`, `triggers`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use astarte_interfaces::Interface;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{Args, CommandFactory, Subcommand, ValueEnum};
use eyre::{Context, eyre};
use uuid::Uuid;

use crate::api::auth::{
    AstarteService, decode_jwt_claims_unverified, generate_ecdsa_p256_keypair, generate_jwt,
};
use crate::cli::external::{ExternalSubcommand, discover_external_subcommands};
use crate::config::base::load_base_configuration;
use crate::config::cluster::load_cluster_configuration;
use crate::config::context::load_context_configuration;
use crate::config::{GlobalOverrides, get_config_dir};
use crate::models::device_id;
use crate::models::trigger::AstarteTrigger;
use crate::output::table::TabWriter;

/// API types accepted by `cleactl utils gen-jwt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum JwtApiType {
    /// Housekeeping API (requires Housekeeping key for signing)
    Housekeeping,
    /// Realm Management API (requires Realm key for signing)
    RealmManagement,
    /// Pairing API (requires Realm key for signing)
    Pairing,
    /// AppEngine API (requires Realm key for signing)
    #[value(name = "appengine")]
    AppEngine,
    /// Astarte Channels (requires Realm key for signing)
    Channels,
    /// Astarte Flow (requires Realm key for signing)
    Flow,
    /// All realm APIs: appengine, realm-management, pairing, channels, and flow
    AllRealmApis,
}

const GEN_JWT_LONG_ABOUT: &str = "\
Generate a signed JWT to access Astarte APIs.

The token will be signed with the key provided through the -k parameter, and will be valid for the API
sets specified as arguments to gen-jwt. If a config context is set and it holds a valid private key to
either its Realm or Housekeeping and -k is not set, those keys will be used.

Supported API sets are:

  appengine        - Generate a token valid for AppEngine API. Requires a Realm key for signing.
  channels         - Generate a token valid for Astarte Channels. Requires a Realm key for signing.
  flow             - Generate a token valid for Astarte Flow. Requires a Realm key for signing.
  realm-management - Generate a token valid for Realm Management API. Requires a Realm key for signing.
  pairing          - Generate a token valid for Pairing API (and Device registration). Requires a Realm key for signing.
  housekeeping     - Generate a token valid for Housekeeping API. Requires the Housekeeping key for signing.

It is possible to specify more than one API set at a time. If API sets bear incompatible keys (e.g. appengine and housekeeping),
generation will fail. For example, to generate a token which supports both appengine and channels:

  cleactl utils gen-jwt appengine channels -k test-realm.key

The \"all-realm-apis\" metatype is provided for convenience: this generates a token for appengine, realm-management,
channels, flow, and pairing. When specified, it cannot be combined with any other type.

Claims can also be specified on a per-API set basis when requesting multiple API sets. Prefix a claim with \"<api set>:\" to apply
the specified claim only to the requested API set. For example:

  cleactl utils gen-jwt all-realm-apis -k test-realm.key -c appengine:GET::.* -c pairing:POST::.*

Would generate a token with only the desired claims for appengine and pairing (and default full-access claims for the remaining realm APIs).";

#[derive(Debug, Args)]
#[command(about = "Various utilities to interact with Astarte")]
pub struct UtilsCmd {
    #[command(subcommand)]
    pub command: UtilsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum UtilsSubcommand {
    /// Generate an ECDSA keypair
    GenKeypair { realm_name: String },
    /// Generate a JWT
    #[command(long_about = GEN_JWT_LONG_ABOUT)]
    GenJwt {
        /// API type(s) to grant access to
        #[arg(required = true, value_enum)]
        types: Vec<JwtApiType>,
        /// Path to the private key in PEM format
        #[arg(short = 'k', long = "private-key", default_value = "")]
        private_key: String,
        /// The list of claims to be added to the JWT (defaults to all-access claims; repeat flag or separate with commas)
        #[arg(short = 'c', long = "claims", value_delimiter = ',')]
        claims: Vec<String>,
        /// Expiry time of the token in seconds. Set to 0 for a token which never expires
        #[arg(short = 'e', long = "expiry", default_value_t = 28800)]
        expiry: i64,
    },
    /// Show claims in a JWT
    ShowJwtClaims {
        token: String,
        /// Pretty print claims
        #[arg(short = 'p', long = "pretty", default_value_t = false)]
        pretty: bool,
    },
    /// Various utilities to handle Astarte Device IDs
    DeviceId(DeviceIdCmd),
    /// Interface utilities
    Interfaces(UtilsInterfacesCmd),
    /// Trigger utilities
    Triggers(UtilsTriggersCmd),
    /// Generate shell completions
    Completions {
        /// Target shell (bash, elvish, fish, powershell, zsh)
        shell: clap_complete::Shell,
        /// Optional directory to write the completion file into (writes to stdout if omitted)
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
    },
    /// Generate manpages for cleactl and all subcommands
    Manpages {
        /// Output directory where `.1` manpage files will be written
        output_dir: PathBuf,
    },
    /// List all available built-in and external subcommands
    ListCommands,
}

#[derive(Debug, Args)]
pub struct DeviceIdCmd {
    #[command(subcommand)]
    pub command: DeviceIdSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum DeviceIdSubcommand {
    /// Validate an Astarte Device ID
    Validate { device_id: String },
    /// Generate a random Astarte Device ID
    GenerateRandom,
    /// Compute an Astarte Device ID from a namespace UUID and string data
    ComputeFromString {
        namespace_uuid: String,
        string_data: String,
    },
    /// Compute an Astarte Device ID from a namespace UUID and base64-encoded bytes
    ComputeFromBytes {
        namespace_uuid: String,
        base64_encoded_data: String,
    },
    /// Convert an Astarte Device ID to a UUID
    ToUuid { device_id: String },
    /// Convert a UUID to an Astarte Device ID
    FromUuid { device_uuid: String },
}

#[derive(Debug, Args)]
pub struct UtilsInterfacesCmd {
    #[command(subcommand)]
    pub command: UtilsInterfacesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum UtilsInterfacesSubcommand {
    /// Validate an interface JSON file
    Validate { interface_file: String },
}

#[derive(Debug, Args)]
pub struct UtilsTriggersCmd {
    #[command(subcommand)]
    pub command: UtilsTriggersSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum UtilsTriggersSubcommand {
    /// Validate a trigger JSON file
    Validate { trigger_file: String },
}

pub fn handle_utils(cmd: UtilsCmd, globals: &GlobalOverrides) -> eyre::Result<()> {
    match cmd.command {
        UtilsSubcommand::GenKeypair { realm_name } => {
            let (priv_pem, pub_pem) = generate_ecdsa_p256_keypair()?;
            let priv_path = format!("{realm_name}_private.pem");
            let pub_path = format!("{realm_name}_public.pem");
            fs::write(&priv_path, priv_pem)
                .wrap_err_with(|| format!("failed to write {priv_path}"))?;
            fs::write(&pub_path, pub_pem)
                .wrap_err_with(|| format!("failed to write {pub_path}"))?;
            println!("Keypair generated successfully");
            println!("Wrote {priv_path}");
            println!("Wrote {pub_path}");
            Ok(())
        }
        UtilsSubcommand::GenJwt {
            types,
            private_key,
            claims,
            expiry,
        } => handle_gen_jwt(&types, &private_key, &claims, expiry, globals),
        UtilsSubcommand::ShowJwtClaims { token, pretty } => {
            let claims = decode_jwt_claims_unverified(&token)?;
            if !pretty {
                println!("{}", serde_json::to_string_pretty(&claims)?);
                return Ok(());
            }
            let mut tw = TabWriter::new(4);
            tw.row(["AppEngine API", &format_opt_vec(&claims.a_aea)]);
            tw.row(["RealmManagement API", &format_opt_vec(&claims.a_rma)]);
            tw.row(["Housekeeping API", &format_opt_vec(&claims.a_ha)]);
            tw.row(["Pairing API", &format_opt_vec(&claims.a_pa)]);
            tw.row(["Channels", &format_opt_vec(&claims.a_ch)]);
            tw.row(["Flow", &format_opt_vec(&claims.a_f)]);
            tw.row(["ExpiresAt", &format_opt_num(claims.exp)]);
            tw.row(["IssuedAt", &format_opt_num(claims.iat)]);
            tw.row(["NotBefore", &format_opt_num(claims.nbf)]);
            tw.row(["Issuer", claims.iss.as_deref().unwrap_or("")]);
            print!("{}", tw.render());
            Ok(())
        }
        UtilsSubcommand::DeviceId(d) => handle_device_id(d),
        UtilsSubcommand::Interfaces(i) => match i.command {
            UtilsInterfacesSubcommand::Validate { interface_file } => {
                let content = fs::read_to_string(&interface_file)
                    .wrap_err_with(|| format!("failed to read {interface_file}"))?;
                match Interface::from_str(&content) {
                    Ok(_) => {
                        println!("{interface_file} is a valid Astarte Interface");
                        Ok(())
                    }
                    Err(err) => Err(eyre!(
                        "{interface_file} is not a valid Astarte Interface: {err}"
                    )),
                }
            }
        },
        UtilsSubcommand::Triggers(t) => match t.command {
            UtilsTriggersSubcommand::Validate { trigger_file } => {
                match AstarteTrigger::parse_from_file(Path::new(&trigger_file)) {
                    Ok(_) => {
                        println!("{trigger_file} is a valid Astarte Trigger");
                        Ok(())
                    }
                    Err(err) => Err(eyre!(
                        "{trigger_file} is not a valid Astarte Trigger: {err}"
                    )),
                }
            }
        },
        UtilsSubcommand::Completions { shell, output } => {
            let mut cmd = crate::cli::Cli::command();
            let bin_name = cmd.get_name().to_string();
            if let Some(dir) = output {
                fs::create_dir_all(&dir)
                    .wrap_err_with(|| format!("failed to create directory {}", dir.display()))?;
                let path = clap_complete::generate_to(shell, &mut cmd, bin_name, &dir)
                    .wrap_err("failed to generate shell completions")?;
                println!("Wrote {}", path.display());
            } else {
                let mut buf = Vec::new();
                clap_complete::generate(shell, &mut cmd, bin_name, &mut buf);
                if let Err(err) = std::io::Write::write_all(&mut std::io::stdout(), &buf)
                    && err.kind() != std::io::ErrorKind::BrokenPipe
                {
                    return Err(err.into());
                }
            }
            Ok(())
        }
        UtilsSubcommand::Manpages { output_dir } => {
            fs::create_dir_all(&output_dir)
                .wrap_err_with(|| format!("failed to create directory {}", output_dir.display()))?;
            clap_mangen::generate_to(crate::cli::Cli::command(), &output_dir)
                .wrap_err("failed to generate manpages")?;
            println!("Generated manpages in {}", output_dir.display());
            Ok(())
        }
        UtilsSubcommand::ListCommands => {
            let builtins = collect_builtin_commands();
            let builtin_names: HashSet<String> = builtins.iter().map(|(n, _)| n.clone()).collect();
            let externals = discover_external_subcommands(&builtin_names);
            print!("{}", format_commands_list(&builtins, &externals));
            Ok(())
        }
    }
}

/// Collects visible built-in root subcommands and their descriptions, sorted by name.
pub fn collect_builtin_commands() -> Vec<(String, String)> {
    let cmd = crate::cli::Cli::command();
    let mut builtins: Vec<(String, String)> = cmd
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
        .map(|sub| {
            let name = sub.get_name().to_string();
            let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
            (name, about)
        })
        .collect();
    builtins.sort_by(|a, b| a.0.cmp(&b.0));
    builtins
}

/// Formats built-in and external subcommands as an aligned table.
pub fn format_commands_list(
    builtins: &[(String, String)],
    externals: &[ExternalSubcommand],
) -> String {
    let mut tw = TabWriter::new(4);
    tw.row(["COMMAND", "TYPE", "DESCRIPTION / PATH"]);
    for (name, about) in builtins {
        tw.row([name.as_str(), "built-in", about.as_str()]);
    }
    for ext in externals {
        let path_str = ext.path.display().to_string();
        tw.row([ext.name.as_str(), "external", path_str.as_str()]);
    }
    tw.render()
}

fn format_opt_vec(v: &Option<Vec<String>>) -> String {
    match v {
        Some(list) => format!("[{}]", list.join(" ")),
        None => "[]".to_string(),
    }
}

fn format_opt_num(v: Option<i64>) -> String {
    v.map_or_else(|| "0".to_string(), |n| n.to_string())
}

fn handle_gen_jwt(
    types: &[JwtApiType],
    private_key: &str,
    claims: &[String],
    expiry: i64,
    globals: &GlobalOverrides,
) -> eyre::Result<()> {
    let token = generate_jwt_for_args(types, private_key, claims, expiry, globals)?;
    println!("{token}");
    Ok(())
}

fn build_services_and_claims(
    types: &[JwtApiType],
    claims: &[String],
) -> eyre::Result<(HashMap<AstarteService, Vec<String>>, bool)> {
    let mut services_and_claims: HashMap<AstarteService, Vec<String>> = HashMap::new();
    let mut should_use_housekeeping_key = false;

    if types.contains(&JwtApiType::AllRealmApis) {
        if types.len() != 1 {
            return Err(eyre!(
                "when specifying all-realm-apis, no other types can be specified"
            ));
        }
        for &svc in AstarteService::ALL_REALM_APIS {
            services_and_claims.insert(svc, Vec::new());
        }
    } else {
        for &t in types {
            let svc = match t {
                JwtApiType::Housekeeping => {
                    if types.len() != 1 {
                        return Err(eyre!(
                            "conflicting API types specified. Specify only API sets which require the same key type for signing"
                        ));
                    }
                    should_use_housekeeping_key = true;
                    AstarteService::Housekeeping
                }
                JwtApiType::RealmManagement => AstarteService::RealmManagement,
                JwtApiType::Pairing => AstarteService::Pairing,
                JwtApiType::AppEngine => AstarteService::AppEngine,
                JwtApiType::Channels => AstarteService::Channels,
                JwtApiType::Flow => AstarteService::Flow,
                JwtApiType::AllRealmApis => unreachable!("handled above"),
            };
            services_and_claims.insert(svc, Vec::new());
        }
    }

    for claim in claims {
        let matched_prefix = AstarteService::ALL.iter().find_map(|&svc| {
            claim
                .strip_prefix(&format!("{}:", svc.as_str()))
                .map(|rest| (svc, rest.to_string()))
        });
        if let Some((svc, c)) = matched_prefix {
            services_and_claims.entry(svc).or_default().push(c);
        } else {
            for list in services_and_claims.values_mut() {
                list.push(claim.clone());
            }
        }
    }

    Ok((services_and_claims, should_use_housekeeping_key))
}

fn generate_jwt_for_args(
    types: &[JwtApiType],
    private_key: &str,
    claims: &[String],
    expiry: i64,
    globals: &GlobalOverrides,
) -> eyre::Result<String> {
    let (services_and_claims, should_use_housekeeping_key) =
        build_services_and_claims(types, claims)?;

    let pem_bytes = if !private_key.is_empty() {
        fs::read(private_key).wrap_err_with(|| format!("failed to read {private_key}"))?
    } else {
        let config_dir = get_config_dir(globals.config_dir.as_deref());
        let base = load_base_configuration(&config_dir)?;
        let ctx_name = globals
            .context
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var("ASTARTE_CONTEXT")
                    .ok()
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(base.current_context);
        let ctx = load_context_configuration(&config_dir, &ctx_name)?;
        let b64_key = if should_use_housekeeping_key {
            let cluster = load_cluster_configuration(&config_dir, &ctx.cluster)?;
            if cluster.housekeeping.key.is_empty() {
                return Err(eyre!(
                    "private key not provided, and current context doesn't have a private housekeeping key"
                ));
            }
            cluster.housekeeping.key
        } else {
            if ctx.realm.key.is_empty() {
                return Err(eyre!(
                    "private key not provided, and current context doesn't have a private realm key"
                ));
            }
            ctx.realm.key
        };
        STANDARD
            .decode(b64_key.trim())
            .wrap_err("failed to decode private key from configuration")?
    };

    generate_jwt(&pem_bytes, &services_and_claims, expiry)
}

fn handle_device_id(cmd: DeviceIdCmd) -> eyre::Result<()> {
    match cmd.command {
        DeviceIdSubcommand::Validate { device_id: id } => {
            if device_id::is_valid(&id) {
                println!("Valid");
                Ok(())
            } else {
                Err(eyre!("{id} is not a valid Astarte Device ID"))
            }
        }
        DeviceIdSubcommand::GenerateRandom => {
            println!("{}", device_id::generate_random());
            Ok(())
        }
        DeviceIdSubcommand::ComputeFromString {
            namespace_uuid,
            string_data,
        } => {
            let ns = Uuid::parse_str(&namespace_uuid)
                .wrap_err_with(|| format!("{namespace_uuid} is not a valid UUID"))?;
            println!("{}", device_id::generate_from_str(ns, &string_data));
            Ok(())
        }
        DeviceIdSubcommand::ComputeFromBytes {
            namespace_uuid,
            base64_encoded_data,
        } => {
            let ns = Uuid::parse_str(&namespace_uuid)
                .wrap_err_with(|| format!("{namespace_uuid} is not a valid UUID"))?;
            let bytes = STANDARD
                .decode(base64_encoded_data.trim())
                .wrap_err("invalid base64 data")?;
            println!("{}", device_id::generate_from_bytes(ns, &bytes));
            Ok(())
        }
        DeviceIdSubcommand::ToUuid { device_id: id } => {
            let u = device_id::to_uuid(&id)?;
            println!("{u}");
            Ok(())
        }
        DeviceIdSubcommand::FromUuid { device_uuid } => {
            let u = Uuid::parse_str(&device_uuid)
                .map_err(|_| eyre!("{device_uuid} is not a valid UUID"))?;
            println!("{}", device_id::from_uuid(u));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use tempfile::TempDir;

    use crate::config::base::{BaseConfigFile, save_base_configuration};
    use crate::config::cluster::{
        ClusterFile, HousekeepingConfiguration, save_cluster_configuration,
    };
    use crate::config::context::{ContextFile, RealmConfiguration, save_context_configuration};

    fn write_temp_private_key(dir: &TempDir, name: &str) -> String {
        let (priv_pem, _) = generate_ecdsa_p256_keypair().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, priv_pem).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn test_gen_jwt_all_realm_apis_default_claims() {
        let dir = TempDir::new().unwrap();
        let key_path = write_temp_private_key(&dir, "realm.pem");

        let token = generate_jwt_for_args(
            &[JwtApiType::AllRealmApis],
            &key_path,
            &[],
            3600,
            &GlobalOverrides::default(),
        )
        .unwrap();

        let decoded = decode_jwt_claims_unverified(&token).unwrap();
        assert_eq!(decoded.a_aea, Some(vec![".*::.*".to_string()]));
        assert_eq!(decoded.a_rma, Some(vec![".*::.*".to_string()]));
        assert_eq!(decoded.a_pa, Some(vec![".*::.*".to_string()]));
        assert_eq!(decoded.a_f, Some(vec![".*::.*".to_string()]));
        assert_eq!(
            decoded.a_ch,
            Some(vec!["JOIN::.*".to_string(), "WATCH::.*".to_string()])
        );
        assert_eq!(decoded.a_ha, None);
        let iat = decoded.iat.expect("iat should be set");
        assert_eq!(decoded.exp, Some(iat + 3600));
    }

    #[test]
    fn test_gen_jwt_all_realm_apis_per_service_claims() {
        let dir = TempDir::new().unwrap();
        let key_path = write_temp_private_key(&dir, "realm.pem");

        let claims = vec![
            "appengine:GET::.*".to_string(),
            "pairing:POST::.*".to_string(),
            "flow:GET::.*".to_string(),
        ];
        let token = generate_jwt_for_args(
            &[JwtApiType::AllRealmApis],
            &key_path,
            &claims,
            3600,
            &GlobalOverrides::default(),
        )
        .unwrap();

        let decoded = decode_jwt_claims_unverified(&token).unwrap();
        assert_eq!(decoded.a_aea, Some(vec!["GET::.*".to_string()]));
        assert_eq!(decoded.a_pa, Some(vec!["POST::.*".to_string()]));
        assert_eq!(decoded.a_f, Some(vec!["GET::.*".to_string()]));
        assert_eq!(decoded.a_rma, Some(vec![".*::.*".to_string()]));
        assert_eq!(
            decoded.a_ch,
            Some(vec!["JOIN::.*".to_string(), "WATCH::.*".to_string()])
        );
        assert_eq!(decoded.a_ha, None);
    }

    #[test]
    fn test_gen_jwt_all_realm_apis_global_claim() {
        let dir = TempDir::new().unwrap();
        let key_path = write_temp_private_key(&dir, "realm.pem");

        let claims = vec!["GET::.*".to_string()];
        let token = generate_jwt_for_args(
            &[JwtApiType::AllRealmApis],
            &key_path,
            &claims,
            3600,
            &GlobalOverrides::default(),
        )
        .unwrap();

        let decoded = decode_jwt_claims_unverified(&token).unwrap();
        let expected = Some(vec!["GET::.*".to_string()]);
        assert_eq!(decoded.a_aea, expected);
        assert_eq!(decoded.a_rma, expected);
        assert_eq!(decoded.a_pa, expected);
        assert_eq!(decoded.a_ch, expected);
        assert_eq!(decoded.a_f, expected);
        assert_eq!(decoded.a_ha, None);
    }

    #[rstest]
    #[case(vec![JwtApiType::AllRealmApis, JwtApiType::AppEngine])]
    #[case(vec![JwtApiType::AppEngine, JwtApiType::AllRealmApis])]
    #[case(vec![JwtApiType::AllRealmApis, JwtApiType::Housekeeping])]
    #[case(vec![JwtApiType::AllRealmApis, JwtApiType::AllRealmApis])]
    fn test_build_services_and_claims_all_realm_apis_rejects_other_types(
        #[case] types: Vec<JwtApiType>,
    ) {
        let err = build_services_and_claims(&types, &[])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("when specifying all-realm-apis, no other types can be specified"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_gen_jwt_housekeeping_and_conflicting_types() {
        let dir = TempDir::new().unwrap();
        let key_path = write_temp_private_key(&dir, "hk.pem");

        let (services, use_hk) =
            build_services_and_claims(&[JwtApiType::Housekeeping], &[]).unwrap();
        assert!(use_hk);
        assert_eq!(services.len(), 1);
        assert!(services.contains_key(&AstarteService::Housekeeping));

        let token = generate_jwt_for_args(
            &[JwtApiType::Housekeeping],
            &key_path,
            &[],
            120,
            &GlobalOverrides::default(),
        )
        .unwrap();
        let decoded = decode_jwt_claims_unverified(&token).unwrap();
        assert_eq!(decoded.a_ha, Some(vec![".*::.*".to_string()]));
        assert_eq!(decoded.a_aea, None);
        assert_eq!(decoded.a_rma, None);
        assert_eq!(decoded.a_pa, None);
        assert_eq!(decoded.a_ch, None);
        assert_eq!(decoded.a_f, None);

        for bad in [
            vec![JwtApiType::Housekeeping, JwtApiType::AppEngine],
            vec![JwtApiType::AppEngine, JwtApiType::Housekeeping],
        ] {
            let err = build_services_and_claims(&bad, &[])
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("conflicting API types specified"),
                "unexpected error: {err}"
            );
        }
    }

    #[test]
    fn test_gen_jwt_multiple_realm_types_and_never_expires() {
        let dir = TempDir::new().unwrap();
        let key_path = write_temp_private_key(&dir, "realm.pem");

        let token = generate_jwt_for_args(
            &[JwtApiType::AppEngine, JwtApiType::Channels],
            &key_path,
            &[],
            0,
            &GlobalOverrides::default(),
        )
        .unwrap();

        let decoded = decode_jwt_claims_unverified(&token).unwrap();
        assert_eq!(decoded.a_aea, Some(vec![".*::.*".to_string()]));
        assert_eq!(
            decoded.a_ch,
            Some(vec!["JOIN::.*".to_string(), "WATCH::.*".to_string()])
        );
        assert_eq!(decoded.a_rma, None);
        assert_eq!(decoded.a_pa, None);
        assert_eq!(decoded.a_f, None);
        assert_eq!(decoded.a_ha, None);
        assert_eq!(decoded.exp, None);
    }

    #[test]
    fn test_gen_jwt_uses_context_keys() {
        let cfg_dir = TempDir::new().unwrap();
        let (realm_priv, _) = generate_ecdsa_p256_keypair().unwrap();
        let (hk_priv, _) = generate_ecdsa_p256_keypair().unwrap();

        save_base_configuration(
            cfg_dir.path(),
            &BaseConfigFile {
                current_context: "testctx".into(),
            },
        )
        .unwrap();
        save_cluster_configuration(
            cfg_dir.path(),
            "testcluster",
            &ClusterFile {
                url: "https://api.astarte.example.com".into(),
                housekeeping: HousekeepingConfiguration {
                    key: STANDARD.encode(hk_priv.as_bytes()),
                    token: String::new(),
                },
                ..Default::default()
            },
            true,
        )
        .unwrap();
        save_context_configuration(
            cfg_dir.path(),
            "testctx",
            &ContextFile {
                cluster: "testcluster".into(),
                realm: RealmConfiguration {
                    name: "testrealm".into(),
                    key: STANDARD.encode(realm_priv.as_bytes()),
                    token: String::new(),
                },
            },
            true,
        )
        .unwrap();

        let globals = GlobalOverrides {
            config_dir: Some(cfg_dir.path().to_string_lossy().into_owned()),
            context: Some("testctx".into()),
            ..Default::default()
        };

        let realm_token =
            generate_jwt_for_args(&[JwtApiType::AllRealmApis], "", &[], 600, &globals).unwrap();
        let realm_claims = decode_jwt_claims_unverified(&realm_token).unwrap();
        assert_eq!(realm_claims.a_aea, Some(vec![".*::.*".to_string()]));
        assert_eq!(realm_claims.a_rma, Some(vec![".*::.*".to_string()]));
        assert_eq!(realm_claims.a_pa, Some(vec![".*::.*".to_string()]));
        assert_eq!(
            realm_claims.a_ch,
            Some(vec!["JOIN::.*".to_string(), "WATCH::.*".to_string()])
        );
        assert_eq!(realm_claims.a_f, Some(vec![".*::.*".to_string()]));
        assert_eq!(realm_claims.a_ha, None);

        let hk_token =
            generate_jwt_for_args(&[JwtApiType::Housekeeping], "", &[], 600, &globals).unwrap();
        let hk_claims = decode_jwt_claims_unverified(&hk_token).unwrap();
        assert_eq!(hk_claims.a_ha, Some(vec![".*::.*".to_string()]));
        assert_eq!(hk_claims.a_aea, None);

        // Missing realm key error
        save_context_configuration(
            cfg_dir.path(),
            "testctx",
            &ContextFile {
                cluster: "testcluster".into(),
                realm: RealmConfiguration {
                    name: "testrealm".into(),
                    key: String::new(),
                    token: String::new(),
                },
            },
            true,
        )
        .unwrap();
        let err = generate_jwt_for_args(&[JwtApiType::AllRealmApis], "", &[], 600, &globals)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "private key not provided, and current context doesn't have a private realm key"
        );

        // Missing housekeeping key error
        save_cluster_configuration(
            cfg_dir.path(),
            "testcluster",
            &ClusterFile {
                url: "https://api.astarte.example.com".into(),
                housekeeping: HousekeepingConfiguration::default(),
                ..Default::default()
            },
            true,
        )
        .unwrap();
        let err = generate_jwt_for_args(&[JwtApiType::Housekeeping], "", &[], 600, &globals)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "private key not provided, and current context doesn't have a private housekeeping key"
        );
    }

    #[test]
    fn test_collect_builtin_commands_and_format_list() {
        let builtins = collect_builtin_commands();
        let names: Vec<&str> = builtins.iter().map(|(n, _)| n.as_str()).collect();
        for expected in [
            "appengine",
            "cluster",
            "config",
            "housekeeping",
            "pairing",
            "realm-management",
            "utils",
            "version",
        ] {
            assert!(
                names.contains(&expected),
                "missing built-in command '{expected}' in {names:?}"
            );
        }
        assert!(!names.contains(&"help"));
        assert!(!names.contains(&"external"));

        let externals = vec![ExternalSubcommand {
            name: "kubernetes".to_string(),
            path: PathBuf::from("/usr/local/bin/cleactl-kubernetes"),
        }];
        let rendered = format_commands_list(&builtins, &externals);
        assert!(rendered.contains("COMMAND"));
        assert!(rendered.contains("built-in"));
        assert!(rendered.contains("external"));
        assert!(rendered.contains("kubernetes"));
        assert!(rendered.contains("/usr/local/bin/cleactl-kubernetes"));
    }
}
