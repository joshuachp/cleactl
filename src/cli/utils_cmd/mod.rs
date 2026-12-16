//! `cleactl utils` subcommands (`gen-keypair`, `gen-jwt`, `show-jwt-claims`, `device-id`,
//! `interfaces`, `triggers`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use astarte_interfaces::Interface;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{Args, Subcommand};
use eyre::{Context, eyre};
use uuid::Uuid;

use crate::api::auth::{
    AstarteService, decode_jwt_claims_unverified, generate_ecdsa_p256_keypair, generate_jwt,
};
use crate::config::base::load_base_configuration;
use crate::config::cluster::load_cluster_configuration;
use crate::config::context::load_context_configuration;
use crate::config::{GlobalOverrides, get_config_dir};
use crate::models::device_id;
use crate::models::trigger::AstarteTrigger;
use crate::output::table::TabWriter;

const JWT_SERVICE_PREFIXES: &[&str] = &[
    "housekeeping",
    "realm-management",
    "pairing",
    "appengine",
    "channels",
    "flow",
];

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
    GenJwt {
        /// API type(s): housekeeping, realm-management, pairing, appengine, channels, flow, or all-realm-apis
        #[arg(required = true)]
        types: Vec<String>,
        /// Path to the private key in PEM format
        #[arg(short = 'k', long = "private-key", default_value = "")]
        private_key: String,
        /// The list of claims to be added to the JWT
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
    }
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
    types: &[String],
    private_key: &str,
    claims: &[String],
    expiry: i64,
    globals: &GlobalOverrides,
) -> eyre::Result<()> {
    let mut services_and_claims: HashMap<AstarteService, Vec<String>> = HashMap::new();
    let mut should_use_housekeeping_key = false;

    if types.iter().any(|t| t == "all-realm-apis") {
        if types.len() != 1 {
            return Err(eyre!(
                "when specifying all-realm-apis, no other types can be specified"
            ));
        }
        for &svc in AstarteService::ALL_REALM_APIS {
            services_and_claims.insert(svc, Vec::new());
        }
    } else {
        for t in types {
            let svc = AstarteService::from_str(t)?;
            if svc == AstarteService::Housekeeping {
                if types.len() != 1 {
                    return Err(eyre!(
                        "conflicting API types specified. Specify only API sets which require the same key type for signing"
                    ));
                }
                should_use_housekeeping_key = true;
            }
            services_and_claims.insert(svc, Vec::new());
        }
    }

    for claim in claims {
        let mut matched_prefix = None;
        for prefix in JWT_SERVICE_PREFIXES {
            if let Some(rest) = claim.strip_prefix(&format!("{prefix}:")) {
                matched_prefix = Some((AstarteService::from_str(prefix)?, rest.to_string()));
                break;
            }
        }
        if let Some((svc, c)) = matched_prefix {
            services_and_claims.entry(svc).or_default().push(c);
        } else {
            for list in services_and_claims.values_mut() {
                list.push(claim.clone());
            }
        }
    }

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

    let token = generate_jwt(&pem_bytes, &services_and_claims, expiry)?;
    println!("{token}");
    Ok(())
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
