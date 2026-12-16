//! `cleactl appengine devices` subcommands.

use std::collections::{BTreeMap, HashMap};

use astarte_interfaces::schema::{Aggregation, InterfaceType, Ownership};
use astarte_interfaces::{AggregationIndividual, Interface, InterfaceMapping, MappingPath};
use chrono::{DateTime, Duration, Utc};
use clap::{Args, Subcommand};
use eyre::{Context, eyre};
use serde_json::{Map, Value};

use crate::api::AstarteClient;
use crate::api::appengine::{
    DatastreamIndividualValue, DatastreamObjectValue, DeviceDetails, DeviceIdentifierType,
    ResultSetOrder, flatten_individual_snapshot_tree, flatten_object_snapshot_tree,
    flatten_properties_tree,
};
use crate::models::device_id;
use crate::models::payload::{
    parse_aggregate_payload, parse_datetime, parse_mapping_type, parse_send_data_payload,
};
use crate::output::table::{PrettyTable, TabWriter, format_byte_size};

use super::should_skip_realm_management_checks;

#[derive(Debug, Args)]
pub struct DevicesCmd {
    #[command(subcommand)]
    pub command: DevicesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum DevicesSubcommand {
    /// List devices
    #[command(alias = "ls")]
    List {
        /// Show full device details
        #[arg(short = 'd', long = "details", default_value_t = false)]
        details: bool,
        /// Filter devices (active-since=<rfc3339>, connected=<bool>)
        #[arg(short = 'f', long = "filter", value_delimiter = ',')]
        filters: Vec<String>,
    },
    /// Show device details
    Show {
        device_id_or_alias: String,
        /// Force how the identifier is interpreted (device-id or alias)
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
    /// Get a data snapshot for a device (all interfaces or a specific interface)
    DataSnapshot {
        device_id_or_alias: String,
        interface_name: Option<String>,
        /// Output format: default, csv, json
        #[arg(short = 'o', long = "output", default_value = "default")]
        output: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
        #[arg(long = "skip-realm-management-checks", default_value_t = false)]
        skip_realm_management_checks: bool,
        #[arg(long = "interface-type", default_value = "")]
        interface_type: String,
    },
    /// Retrieve time-window datastream samples
    GetSamples {
        device_id_or_alias: String,
        interface_name: String,
        path: Option<String>,
        /// Maximum number of samples to retrieve (<= 0 for all)
        #[arg(short = 'c', long = "count", default_value_t = 10000)]
        count: i64,
        /// Retrieve samples in ascending chronological order
        #[arg(long = "ascending", default_value_t = false)]
        ascending: bool,
        /// Start timestamp
        #[arg(long = "since", default_value = "")]
        since: String,
        /// End timestamp
        #[arg(long = "to", default_value = "")]
        to: String,
        /// Output format: default, csv, json
        #[arg(short = 'o', long = "output", default_value = "default")]
        output: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
        /// Treat interface as aggregate (used when --skip-realm-management-checks is set)
        #[arg(long = "aggregate", default_value_t = false)]
        aggregate: bool,
        #[arg(long = "skip-realm-management-checks", default_value_t = false)]
        skip_realm_management_checks: bool,
    },
    /// Send data to a server-owned interface (deprecated: use publish-datastream or set-property)
    SendData(SendDataArgs),
    /// Publish data on a server-owned datastream interface
    PublishDatastream(SendDataArgs),
    /// Set a server-owned property
    SetProperty(SetPropertyArgs),
    /// Unset a server-owned property
    UnsetProperty(UnsetPropertyArgs),
    /// Manage device aliases
    #[command(alias = "alias")]
    Aliases(AliasesCmd),
    /// Manage device attributes
    Attributes(AttributesCmd),
    /// Manage device credentials
    Credentials(CredentialsCmd),
}

#[derive(Debug, Args)]
pub struct SendDataArgs {
    pub device_id_or_alias: String,
    pub interface_name: String,
    pub path: String,
    pub data: String,
    #[arg(long = "force-id-type", default_value = "")]
    pub force_id_type: String,
    #[arg(long = "skip-realm-management-checks", default_value_t = false)]
    pub skip_realm_management_checks: bool,
    #[arg(long = "interface-type", default_value = "")]
    pub interface_type: String,
    #[arg(long = "payload-type", default_value = "")]
    pub payload_type: String,
}

#[derive(Debug, Args)]
pub struct SetPropertyArgs {
    pub device_id_or_alias: String,
    pub interface_name: String,
    pub path: String,
    pub data: String,
    #[arg(long = "force-id-type", default_value = "")]
    pub force_id_type: String,
    #[arg(long = "skip-realm-management-checks", default_value_t = false)]
    pub skip_realm_management_checks: bool,
    #[arg(long = "payload-type", default_value = "")]
    pub payload_type: String,
}

#[derive(Debug, Args)]
pub struct UnsetPropertyArgs {
    pub device_id_or_alias: String,
    pub interface_name: String,
    pub path: String,
    #[arg(long = "force-id-type", default_value = "")]
    pub force_id_type: String,
    #[arg(long = "skip-realm-management-checks", default_value_t = false)]
    pub skip_realm_management_checks: bool,
    #[arg(long = "payload-type", default_value = "")]
    pub payload_type: String,
}

#[derive(Debug, Args)]
pub struct AliasesCmd {
    #[command(subcommand)]
    pub command: AliasesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum AliasesSubcommand {
    /// List aliases of a device
    #[command(alias = "ls")]
    List { device_id: String },
    /// Add an alias to a device (<alias-tag>=<alias>)
    Add { device_id: String, alias_kv: String },
    /// Remove an alias from a device
    #[command(alias = "rm")]
    Remove {
        device_id: String,
        alias_tag: String,
    },
}

#[derive(Debug, Args)]
pub struct AttributesCmd {
    #[command(subcommand)]
    pub command: AttributesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum AttributesSubcommand {
    /// List attributes of a device
    #[command(alias = "ls")]
    List {
        device_id_or_alias: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
    /// Set an attribute on a device (<key>=<value>)
    Set {
        device_id_or_alias: String,
        attribute_kv: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
    /// Remove an attribute from a device
    #[command(alias = "rm")]
    Remove {
        device_id_or_alias: String,
        key: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
}

#[derive(Debug, Args)]
pub struct CredentialsCmd {
    #[arg(long = "force-id-type", global = true, default_value = "")]
    pub force_id_type: String,
    #[command(subcommand)]
    pub command: CredentialsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum CredentialsSubcommand {
    /// Inhibit or allow device credentials (<true|false>)
    Inhibit {
        device_id_or_alias: String,
        inhibit: String,
    },
}

pub async fn handle_devices(
    cmd: DevicesCmd,
    client: &AstarteClient,
    realm: &str,
    explicit_token_passed: bool,
) -> eyre::Result<()> {
    match cmd.command {
        DevicesSubcommand::List { details, filters } => {
            handle_devices_list(client, realm, details, &filters).await
        }
        DevicesSubcommand::Show {
            device_id_or_alias,
            force_id_type,
        } => {
            let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
            let details = client
                .get_device_details(realm, &device_id_or_alias, id_type)
                .await?;
            print!("{}", format_device_details(&details));
            Ok(())
        }
        DevicesSubcommand::DataSnapshot {
            device_id_or_alias,
            interface_name,
            output,
            force_id_type,
            skip_realm_management_checks,
            interface_type,
        } => {
            handle_data_snapshot(
                client,
                realm,
                &device_id_or_alias,
                interface_name.as_deref(),
                &output,
                &force_id_type,
                should_skip_realm_management_checks(
                    client,
                    skip_realm_management_checks,
                    explicit_token_passed,
                ),
                &interface_type,
            )
            .await
        }
        DevicesSubcommand::GetSamples {
            device_id_or_alias,
            interface_name,
            path,
            count,
            ascending,
            since,
            to,
            output,
            force_id_type,
            aggregate,
            skip_realm_management_checks,
        } => {
            handle_get_samples(
                client,
                realm,
                &device_id_or_alias,
                &interface_name,
                path.as_deref().unwrap_or(""),
                count,
                ascending,
                &since,
                &to,
                &output,
                &force_id_type,
                aggregate,
                should_skip_realm_management_checks(
                    client,
                    skip_realm_management_checks,
                    explicit_token_passed,
                ),
            )
            .await
        }
        DevicesSubcommand::SendData(args) => {
            println!(
                "This command is deprecated, use publish-datastream, set-property or unset-property instead"
            );
            println!("Cannot unset property with this command");
            let skip = should_skip_realm_management_checks(
                client,
                args.skip_realm_management_checks,
                explicit_token_passed,
            );
            let id_type =
                DeviceIdentifierType::from_flag(&args.device_id_or_alias, &args.force_id_type)?;
            let proto = resolve_proto_interface(
                client,
                realm,
                &args.device_id_or_alias,
                id_type,
                &args.interface_name,
                &args.interface_type,
                skip,
            )
            .await?;
            if proto.interface_type == InterfaceType::Properties {
                let set_args = SetPropertyArgs {
                    device_id_or_alias: args.device_id_or_alias,
                    interface_name: args.interface_name,
                    path: args.path,
                    data: args.data,
                    force_id_type: args.force_id_type,
                    skip_realm_management_checks: args.skip_realm_management_checks,
                    payload_type: args.payload_type,
                };
                handle_set_property(client, realm, set_args, skip).await
            } else {
                handle_publish_datastream(client, realm, args, skip).await
            }
        }
        DevicesSubcommand::PublishDatastream(args) => {
            let skip = should_skip_realm_management_checks(
                client,
                args.skip_realm_management_checks,
                explicit_token_passed,
            );
            handle_publish_datastream(client, realm, args, skip).await
        }
        DevicesSubcommand::SetProperty(args) => {
            let skip = should_skip_realm_management_checks(
                client,
                args.skip_realm_management_checks,
                explicit_token_passed,
            );
            handle_set_property(client, realm, args, skip).await
        }
        DevicesSubcommand::UnsetProperty(args) => {
            let skip = should_skip_realm_management_checks(
                client,
                args.skip_realm_management_checks,
                explicit_token_passed,
            );
            handle_unset_property(client, realm, args, skip).await
        }
        DevicesSubcommand::Aliases(a) => handle_aliases(a, client, realm).await,
        DevicesSubcommand::Attributes(a) => handle_attributes(a, client, realm).await,
        DevicesSubcommand::Credentials(c) => match c.command {
            CredentialsSubcommand::Inhibit {
                device_id_or_alias,
                inhibit,
            } => {
                let id_type =
                    DeviceIdentifierType::from_flag(&device_id_or_alias, &c.force_id_type)?;
                let flag = crate::models::payload::parse_go_bool(&inhibit)
                    .map_err(|_| eyre!("the second argument should be one of: [true false]"))?;
                client
                    .set_device_inhibited(realm, &device_id_or_alias, id_type, flag)
                    .await?;
                println!("ok");
                Ok(())
            }
        },
    }
}

#[derive(Debug)]
struct ParsedFilters {
    active_since: Option<DateTime<Utc>>,
    connected: Option<bool>,
}

fn parse_device_filters(filters: &[String]) -> eyre::Result<ParsedFilters> {
    let mut out = ParsedFilters {
        active_since: None,
        connected: None,
    };
    for raw in filters {
        let parts: Vec<&str> = raw.split('=').collect();
        if parts.len() != 2 {
            return Err(eyre!("invalid filter format '{raw}', expected key=value"));
        }
        match parts[0] {
            "active-since" => {
                let dt = DateTime::parse_from_rfc3339(parts[1])
                    .wrap_err("invalid RFC3339 timestamp for active-since")?
                    .with_timezone(&Utc);
                if dt > Utc::now() {
                    return Err(eyre!("active-since timestamp cannot be in the future"));
                }
                out.active_since = Some(dt);
            }
            "connected" => {
                let b = crate::models::payload::parse_go_bool(parts[1])?;
                out.connected = Some(b);
            }
            other => {
                return Err(eyre!("unknown filter '{other}'"));
            }
        }
    }
    Ok(out)
}

fn matches_filters(d: &DeviceDetails, f: &ParsedFilters) -> bool {
    if let Some(conn) = f.connected
        && d.connected != conn
    {
        return false;
    }
    if let Some(since) = f.active_since {
        let active = d.connected || d.last_disconnection.is_some_and(|ld| ld > since);
        if !active {
            return false;
        }
    }
    true
}

async fn handle_devices_list(
    client: &AstarteClient,
    realm: &str,
    details: bool,
    filters: &[String],
) -> eyre::Result<()> {
    let parsed_filters = parse_device_filters(filters)?;
    let has_filters = !filters.is_empty();

    if !details && !has_filters {
        let mut all_ids = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let (page, next) = client
                .list_devices_id_page(realm, 100, token.as_deref())
                .await?;
            all_ids.extend(page);
            token = next;
            if token.is_none() {
                break;
            }
        }
        println!("[{}]", all_ids.join(" "));
        return Ok(());
    }

    let mut token: Option<String> = None;
    loop {
        let (page, next) = client
            .list_devices_details_page(realm, 100, token.as_deref())
            .await?;
        for d in page {
            if !matches_filters(&d, &parsed_filters) {
                continue;
            }
            if details {
                println!("{}", format_device_details(&d));
            } else {
                println!("{}", d.id);
            }
        }
        token = next;
        if token.is_none() {
            break;
        }
    }
    Ok(())
}

/// Formats [`DeviceDetails`] identically to `astartectl`'s `prettyPrintDeviceDetails`.
pub fn format_device_details(d: &DeviceDetails) -> String {
    let mut tw = TabWriter::new(4);
    if d.credentials_inhibited {
        tw.row(["Credentials Inhibited:", "true"]);
    }
    tw.row(["Device ID:", &d.id]);
    tw.row(["Connected:", &d.connected.to_string()]);
    tw.row(["Last Connection:", &format_opt_dt(d.last_connection)]);
    tw.row(["Last Disconnection:", &format_opt_dt(d.last_disconnection)]);
    if !d.introspection.is_empty() {
        tw.row(["Introspection:", ""]);
        for (name, info) in &d.introspection {
            let mut line = format!("{name} v{}.{}", info.major, info.minor);
            if info.exchanged_messages > 0 {
                line.push_str(&format!(" exchanged messages: {}", info.exchanged_messages));
            }
            if info.exchanged_bytes > 0 {
                line.push_str(&format!(
                    " exchanged bytes: {}",
                    format_byte_size(info.exchanged_bytes)
                ));
            }
            tw.row(["", &line]);
        }
    }
    if !d.aliases.is_empty() {
        tw.row(["Aliases:", ""]);
        for (k, v) in &d.aliases {
            tw.row(["", &format!("{k}: {v}")]);
        }
    }
    tw.row(["Received Messages:", &d.total_received_messages.to_string()]);
    tw.row(["Data Received:", &format_byte_size(d.total_received_bytes)]);
    if !d.previous_interfaces.is_empty() {
        tw.row(["Previous Interfaces:", ""]);
        for info in &d.previous_interfaces {
            let mut line = format!("{} v{}.{}", info.name, info.major, info.minor);
            if info.exchanged_messages > 0 {
                line.push_str(&format!(" exchanged messages: {}", info.exchanged_messages));
            }
            if info.exchanged_bytes > 0 {
                line.push_str(&format!(
                    " exchanged bytes: {}",
                    format_byte_size(info.exchanged_bytes)
                ));
            }
            tw.row(["", &line]);
        }
    }
    tw.row(["Last Seen IP:", &d.last_seen_ip]);
    tw.row([
        "Last Credentials Request IP:",
        &d.last_credentials_request_ip,
    ]);
    tw.row(["First Registration:", &format_opt_dt(d.first_registration)]);
    tw.row([
        "First Credentials Request:",
        &format_opt_dt(d.first_credentials_request),
    ]);
    tw.render()
}

fn format_opt_dt(dt: Option<DateTime<Utc>>) -> String {
    dt.map_or_else(
        || "0001-01-01 00:00:00 +0000 UTC".to_string(),
        |d| d.format("%Y-%m-%d %H:%M:%S %z UTC").to_string(),
    )
}

#[derive(Debug, Clone)]
struct ProtoInterface {
    name: String,
    interface_type: InterfaceType,
    aggregation: Aggregation,
    ownership: Option<Ownership>,
    full: Option<Interface>,
}

async fn resolve_proto_interface(
    client: &AstarteClient,
    realm: &str,
    device_id_or_alias: &str,
    id_type: DeviceIdentifierType,
    interface_name: &str,
    interface_type_flag: &str,
    skip_rm_checks: bool,
) -> eyre::Result<ProtoInterface> {
    if skip_rm_checks {
        let (interface_type, aggregation) = match interface_type_flag {
            "properties" => (InterfaceType::Properties, Aggregation::Individual),
            "individual-datastream" | "individual-parametric-datastream" => {
                (InterfaceType::Datastream, Aggregation::Individual)
            }
            "aggregate-datastream" | "aggregate-parametric-datastream" => {
                (InterfaceType::Datastream, Aggregation::Object)
            }
            other => {
                return Err(eyre!(
                    "invalid --interface-type '{other}': valid options are properties, individual-datastream, aggregate-datastream, individual-parametric-datastream, aggregate-parametric-datastream"
                ));
            }
        };
        return Ok(ProtoInterface {
            name: interface_name.to_string(),
            interface_type,
            aggregation,
            ownership: None,
            full: None,
        });
    }

    let details = client
        .get_device_details(realm, device_id_or_alias, id_type)
        .await?;
    let intro = details
        .introspection
        .get(interface_name)
        .ok_or_else(|| eyre!("interface {interface_name} not found in device introspection"))?;
    let json = client
        .get_interface_json(realm, interface_name, intro.major)
        .await?;
    let iface: Interface = serde_json::from_value(json).wrap_err("invalid interface schema")?;
    Ok(ProtoInterface {
        name: iface.interface_name().to_string(),
        interface_type: iface.interface_type(),
        aggregation: iface.aggregation(),
        ownership: Some(iface.ownership()),
        full: Some(iface),
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_data_snapshot(
    client: &AstarteClient,
    realm: &str,
    device_id_or_alias: &str,
    interface_name: Option<&str>,
    output_fmt: &str,
    force_id_type: &str,
    skip_rm_checks: bool,
    interface_type_flag: &str,
) -> eyre::Result<()> {
    if !matches!(output_fmt, "default" | "csv" | "json") {
        return Err(eyre!("invalid output format '{output_fmt}'"));
    }

    let id_type = DeviceIdentifierType::from_flag(device_id_or_alias, force_id_type)?;
    if skip_rm_checks && (interface_name.is_none() || interface_type_flag.is_empty()) {
        return Err(eyre!(
            "when --skip-realm-management-checks is set, both interface_name and --interface-type are required"
        ));
    }

    let mut interfaces: Vec<ProtoInterface> = Vec::new();
    let full_snapshot = interface_name.is_none();
    if let Some(iface_name) = interface_name {
        let proto = resolve_proto_interface(
            client,
            realm,
            device_id_or_alias,
            id_type,
            iface_name,
            interface_type_flag,
            skip_rm_checks,
        )
        .await?;
        interfaces.push(proto);
    } else {
        let details = client
            .get_device_details(realm, device_id_or_alias, id_type)
            .await?;
        for (name, intro) in details.introspection {
            match client.get_interface_json(realm, &name, intro.major).await {
                Ok(json) => {
                    if let Ok(iface) = serde_json::from_value::<Interface>(json) {
                        interfaces.push(ProtoInterface {
                            name: iface.interface_name().to_string(),
                            interface_type: iface.interface_type(),
                            aggregation: iface.aggregation(),
                            ownership: Some(iface.ownership()),
                            full: Some(iface),
                        });
                    }
                }
                Err(err) => {
                    eprintln!("warn: couldn't fetch interface {name}: {err}");
                }
            }
        }
    }

    let mut table = PrettyTable::new();
    if full_snapshot {
        table.set_header([
            "Interface",
            "Path",
            "Value",
            "Ownership",
            "Timestamp (Datastream only)",
        ]);
    } else if interfaces.first().map(|i| i.interface_type) == Some(InterfaceType::Properties) {
        table.set_header(["Interface", "Path", "Value"]);
    } else {
        table.set_header(["Interface", "Path", "Value", "Timestamp"]);
    }

    let mut json_output: BTreeMap<String, Value> = BTreeMap::new();

    for iface in &interfaces {
        let raw = match client
            .get_interface_raw_snapshot(realm, device_id_or_alias, id_type, &iface.name)
            .await
        {
            Ok(v) => v,
            Err(err) if full_snapshot => {
                eprintln!("warn: couldn't fetch snapshot for {}: {err}", iface.name);
                continue;
            }
            Err(err) => return Err(err),
        };

        let ownership_str = iface.ownership.map_or_else(String::new, |o| o.to_string());

        match (iface.interface_type, iface.aggregation) {
            (InterfaceType::Datastream, Aggregation::Object) => {
                let mut map = HashMap::new();
                flatten_object_snapshot_tree(&raw, "", &mut map);
                if output_fmt == "json" {
                    if !map.is_empty() {
                        json_output.insert(iface.name.clone(), raw);
                    }
                } else {
                    let mut paths: Vec<String> = map.keys().cloned().collect();
                    paths.sort();
                    for path in paths {
                        let sample = &map[&path];
                        let ts = format_sample_ts(sample.timestamp, output_fmt);
                        for (k, v) in &sample.values {
                            let val_str = format_snapshot_val(v);
                            let full_p = format!("{path}/{k}");
                            if full_snapshot {
                                table.add_row([
                                    iface.name.as_str(),
                                    &full_p,
                                    &val_str,
                                    &ownership_str,
                                    &ts,
                                ]);
                            } else {
                                table.add_row([iface.name.as_str(), &full_p, &val_str, &ts]);
                            }
                        }
                    }
                }
            }
            (InterfaceType::Datastream, Aggregation::Individual) => {
                let mut map = HashMap::new();
                flatten_individual_snapshot_tree(&raw, "", &mut map);
                if output_fmt == "json" {
                    json_output.insert(iface.name.clone(), serde_json::to_value(&map)?);
                } else {
                    let mut paths: Vec<String> = map.keys().cloned().collect();
                    paths.sort();
                    for path in paths {
                        let sample = &map[&path];
                        let val_str = format_snapshot_val(&sample.value);
                        let ts = format_sample_ts(sample.effective_timestamp(), output_fmt);
                        if full_snapshot {
                            table.add_row([
                                iface.name.as_str(),
                                &path,
                                &val_str,
                                &ownership_str,
                                &ts,
                            ]);
                        } else {
                            table.add_row([iface.name.as_str(), &path, &val_str, &ts]);
                        }
                    }
                }
            }
            (InterfaceType::Properties, _) => {
                let mut map = HashMap::new();
                flatten_properties_tree(&raw, "", &mut map);
                if output_fmt == "json" {
                    json_output.insert(iface.name.clone(), serde_json::to_value(&map)?);
                } else {
                    let mut paths: Vec<String> = map.keys().cloned().collect();
                    paths.sort();
                    for path in paths {
                        let val_str = format_snapshot_val(&map[&path]);
                        if full_snapshot {
                            table.add_row([
                                iface.name.as_str(),
                                &path,
                                &val_str,
                                &ownership_str,
                                "",
                            ]);
                        } else {
                            table.add_row([iface.name.as_str(), &path, &val_str]);
                        }
                    }
                }
            }
        }
    }

    match output_fmt {
        "json" => println!("{}", serde_json::to_string_pretty(&json_output)?),
        "csv" => print!("{}", table.render_csv()),
        _ => print!("{}", table.render()),
    }
    Ok(())
}

fn format_snapshot_val(v: &Value) -> String {
    match v {
        Value::Null => "(null)".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn format_sample_ts(ts: Option<DateTime<Utc>>, output_fmt: &str) -> String {
    let Some(dt) = ts else {
        return String::new();
    };
    if output_fmt == "csv" {
        dt.to_rfc3339()
    } else {
        dt.format("%Y-%m-%d %H:%M:%S%.f %z UTC").to_string()
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_get_samples(
    client: &AstarteClient,
    realm: &str,
    device_id_or_alias: &str,
    interface_name: &str,
    path: &str,
    count: i64,
    ascending: bool,
    since_str: &str,
    to_str: &str,
    output_fmt: &str,
    force_id_type: &str,
    aggregate_flag: bool,
    skip_rm_checks: bool,
) -> eyre::Result<()> {
    if !matches!(output_fmt, "default" | "csv" | "json") {
        return Err(eyre!("invalid output format '{output_fmt}'"));
    }

    let id_type = DeviceIdentifierType::from_flag(device_id_or_alias, force_id_type)?;
    let since_time = if since_str.is_empty() {
        None
    } else {
        Some(parse_datetime(since_str, true)?)
    };
    let to_time = if to_str.is_empty() {
        Utc::now()
    } else {
        parse_datetime(to_str, true)?
    };

    let is_aggregate = if !skip_rm_checks {
        let details = client
            .get_device_details(realm, device_id_or_alias, id_type)
            .await?;
        let intro = details
            .introspection
            .get(interface_name)
            .ok_or_else(|| eyre!("interface {interface_name} not found in device introspection"))?;
        let json = client
            .get_interface_json(realm, interface_name, intro.major)
            .await?;
        let iface: Interface = serde_json::from_value(json)?;
        if iface.interface_type() != InterfaceType::Datastream {
            return Err(eyre!("{interface_name} is not a datastream interface"));
        }
        let is_aggr = iface.aggregation() == Aggregation::Object;
        if !is_aggr && path.is_empty() {
            return Err(eyre!(
                "path is required for individual datastream interfaces"
            ));
        }
        if !path.is_empty() {
            let _mp = MappingPath::try_from(path)
                .wrap_err_with(|| format!("invalid interface path '{path}'"))?;
        }
        is_aggr
    } else {
        aggregate_flag
    };

    let order = if ascending {
        ResultSetOrder::Ascending
    } else {
        ResultSetOrder::Descending
    };
    let page_size = 100usize;
    let max_items = if count <= 0 {
        usize::MAX
    } else {
        count as usize
    };

    let mut cur_since = since_time;
    let mut cur_since_after: Option<DateTime<Utc>> = None;
    let mut cur_to = Some(to_time);
    let mut collected_array: Vec<Value> = Vec::new();
    let mut collected_map: Map<String, Value> = Map::new();
    let mut saw_map = false;

    loop {
        let remaining = max_items.saturating_sub(if saw_map {
            count_map_items(&collected_map, is_aggregate)
        } else {
            collected_array.len()
        });
        if remaining == 0 {
            break;
        }
        let req_limit = remaining.min(page_size);

        let raw = client
            .get_samples_raw(
                realm,
                device_id_or_alias,
                id_type,
                interface_name,
                path,
                cur_since,
                cur_since_after,
                cur_to,
                req_limit,
            )
            .await?;

        let mut page_count = 0usize;
        let mut min_ts: Option<DateTime<Utc>> = None;
        let mut max_ts: Option<DateTime<Utc>> = None;

        match raw {
            Value::Array(arr) => {
                page_count = arr.len();
                for item in &arr {
                    if let Some(ts) = extract_ts_from_sample(item) {
                        min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
                        max_ts = Some(max_ts.map_or(ts, |m| m.max(ts)));
                    }
                }
                collected_array.extend(arr);
            }
            Value::Object(obj) => {
                saw_map = true;
                for (k, v) in obj {
                    match v {
                        Value::Array(arr) => {
                            page_count += arr.len();
                            for item in &arr {
                                if let Some(ts) = extract_ts_from_sample(item) {
                                    min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
                                    max_ts = Some(max_ts.map_or(ts, |m| m.max(ts)));
                                }
                            }
                            let entry = collected_map
                                .entry(k)
                                .or_insert_with(|| Value::Array(Vec::new()));
                            if let Some(existing) = entry.as_array_mut() {
                                existing.extend(arr);
                            }
                        }
                        other => {
                            page_count += 1;
                            if let Some(ts) = extract_ts_from_sample(&other) {
                                min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
                                max_ts = Some(max_ts.map_or(ts, |m| m.max(ts)));
                            }
                            collected_map.insert(k, other);
                        }
                    }
                }
            }
            _ => break,
        }

        if page_count < req_limit || saw_map {
            // Map responses represent a full snapshot-like multi-path response or single page.
            break;
        }

        match order {
            ResultSetOrder::Ascending => {
                let Some(ts) = max_ts else {
                    break;
                };
                if ts >= to_time {
                    break;
                }
                cur_since = None;
                cur_since_after = Some(ts);
            }
            ResultSetOrder::Descending => {
                let Some(ts) = min_ts else {
                    break;
                };
                let next_to = ts - Duration::milliseconds(1);
                if since_time.is_some_and(|s| next_to < s) {
                    break;
                }
                cur_to = Some(next_to);
            }
        }
    }

    if output_fmt == "json" {
        if saw_map {
            println!("{}", serde_json::to_string_pretty(&collected_map)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&collected_array)?);
        }
        return Ok(());
    }

    let mut table = PrettyTable::new();
    if !saw_map {
        if !is_aggregate {
            table.set_header(["Timestamp", "Value"]);
            for item in &collected_array {
                if let Ok(s) = serde_json::from_value::<DatastreamIndividualValue>(item.clone()) {
                    table.add_row([
                        format_sample_ts(s.effective_timestamp(), output_fmt),
                        format_snapshot_val(&s.value),
                    ]);
                }
            }
        } else if let Some(first) = collected_array.first()
            && let Ok(first_obj) = serde_json::from_value::<DatastreamObjectValue>(first.clone())
        {
            let mut header = vec!["Timestamp".to_string()];
            header.extend(first_obj.values.keys().cloned());
            table.set_header(header);
            for item in &collected_array {
                if let Ok(obj) = serde_json::from_value::<DatastreamObjectValue>(item.clone()) {
                    let mut row = vec![format_sample_ts(obj.timestamp, output_fmt)];
                    for k in first_obj.values.keys() {
                        row.push(
                            obj.values
                                .get(k)
                                .map_or_else(|| "(null)".to_string(), format_snapshot_val),
                        );
                    }
                    table.add_row(row);
                }
            }
        }
    } else if !is_aggregate {
        table.set_header(["Path", "Timestamp", "Value"]);
        for (p, v) in &collected_map {
            if let Ok(s) = serde_json::from_value::<DatastreamIndividualValue>(v.clone()) {
                table.add_row([
                    p.clone(),
                    format_sample_ts(s.effective_timestamp(), output_fmt),
                    format_snapshot_val(&s.value),
                ]);
            }
        }
    } else {
        let mut field_keys: Option<Vec<String>> = None;
        for v in collected_map.values() {
            if let Some(arr) = v.as_array()
                && let Some(first) = arr.first()
                && let Ok(obj) = serde_json::from_value::<DatastreamObjectValue>(first.clone())
            {
                field_keys = Some(obj.values.keys().cloned().collect());
                break;
            }
        }
        if let Some(keys) = field_keys {
            let mut header = vec!["Base path".to_string(), "Timestamp".to_string()];
            header.extend(keys.clone());
            table.set_header(header);
            for (bp, v) in &collected_map {
                if let Some(arr) = v.as_array() {
                    for item in arr {
                        if let Ok(obj) =
                            serde_json::from_value::<DatastreamObjectValue>(item.clone())
                        {
                            let mut row =
                                vec![bp.clone(), format_sample_ts(obj.timestamp, output_fmt)];
                            for k in &keys {
                                row.push(
                                    obj.values
                                        .get(k)
                                        .map_or_else(|| "(null)".to_string(), format_snapshot_val),
                                );
                            }
                            table.add_row(row);
                        }
                    }
                }
            }
        }
    }

    if output_fmt == "csv" {
        print!("{}", table.render_csv());
    } else {
        print!("{}", table.render());
    }
    Ok(())
}

fn count_map_items(map: &Map<String, Value>, is_aggregate: bool) -> usize {
    if !is_aggregate {
        return map.len();
    }
    map.values().map(|v| v.as_array().map_or(1, Vec::len)).sum()
}

fn extract_ts_from_sample(v: &Value) -> Option<DateTime<Utc>> {
    let ts_str = v
        .get("timestamp")
        .or_else(|| v.get("reception_timestamp"))
        .and_then(Value::as_str)?;
    DateTime::parse_from_rfc3339(ts_str)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

async fn handle_publish_datastream(
    client: &AstarteClient,
    realm: &str,
    args: SendDataArgs,
    skip_rm_checks: bool,
) -> eyre::Result<()> {
    let id_type = DeviceIdentifierType::from_flag(&args.device_id_or_alias, &args.force_id_type)?;
    if skip_rm_checks && args.interface_type.is_empty() {
        return Err(eyre!(
            "when --skip-realm-management-checks is set, --interface-type is required"
        ));
    }

    let proto = resolve_proto_interface(
        client,
        realm,
        &args.device_id_or_alias,
        id_type,
        &args.interface_name,
        &args.interface_type,
        skip_rm_checks,
    )
    .await?;

    if proto.interface_type == InterfaceType::Properties {
        return Err(eyre!("invalid command, use set-property or unset-property"));
    }
    if let Some(Ownership::Device) = proto.ownership {
        return Err(eyre!(
            "cannot publish datastream on device-owned interface {}",
            proto.name
        ));
    }

    let payload_value = if !args.payload_type.is_empty() {
        let mt = parse_mapping_type(&args.payload_type)?;
        parse_send_data_payload(&args.data, mt)?
    } else if proto.aggregation == Aggregation::Object {
        if let Some(full) = &proto.full {
            parse_aggregate_payload(&args.data, full, &args.path, false)?
        } else {
            serde_json::from_str(&args.data)
                .wrap_err("aggregate payload must be a valid JSON object")?
        }
    } else if let Some(full) = &proto.full {
        let ds_ind = full
            .as_datastream_individual()
            .ok_or_else(|| eyre!("expected individual datastream interface"))?;
        let mp = MappingPath::try_from(args.path.as_str())
            .wrap_err_with(|| format!("invalid path '{}'", args.path))?;
        let mapping = ds_ind
            .mapping(&mp)
            .ok_or_else(|| eyre!("path '{}' not found in interface {}", args.path, proto.name))?;
        parse_send_data_payload(&args.data, mapping.mapping_type())?
    } else {
        return Err(eyre!(
            "--payload-type is required for individual datastream when --skip-realm-management-checks is set"
        ));
    };

    client
        .send_datastream(
            realm,
            &args.device_id_or_alias,
            id_type,
            &args.interface_name,
            &args.path,
            &payload_value,
        )
        .await?;
    println!("ok");
    Ok(())
}

async fn handle_set_property(
    client: &AstarteClient,
    realm: &str,
    args: SetPropertyArgs,
    skip_rm_checks: bool,
) -> eyre::Result<()> {
    let id_type = DeviceIdentifierType::from_flag(&args.device_id_or_alias, &args.force_id_type)?;
    let proto = resolve_proto_interface(
        client,
        realm,
        &args.device_id_or_alias,
        id_type,
        &args.interface_name,
        "properties",
        skip_rm_checks,
    )
    .await?;

    if proto.interface_type != InterfaceType::Properties {
        return Err(eyre!("invalid command, use publish-datastream"));
    }
    if let Some(Ownership::Device) = proto.ownership {
        return Err(eyre!(
            "cannot set property on device-owned interface {}",
            proto.name
        ));
    }

    let payload_value = if !args.payload_type.is_empty() {
        let mt = parse_mapping_type(&args.payload_type)?;
        parse_send_data_payload(&args.data, mt)?
    } else if let Some(full) = &proto.full {
        let props = full
            .as_properties()
            .ok_or_else(|| eyre!("expected properties interface"))?;
        let mp = MappingPath::try_from(args.path.as_str())
            .wrap_err_with(|| format!("invalid path '{}'", args.path))?;
        let mapping = props
            .mapping(&mp)
            .ok_or_else(|| eyre!("path '{}' not found in interface {}", args.path, proto.name))?;
        parse_send_data_payload(&args.data, mapping.mapping_type())?
    } else {
        Value::String(args.data)
    };

    client
        .set_property(
            realm,
            &args.device_id_or_alias,
            id_type,
            &args.interface_name,
            &args.path,
            &payload_value,
        )
        .await?;
    println!("ok");
    Ok(())
}

async fn handle_unset_property(
    client: &AstarteClient,
    realm: &str,
    args: UnsetPropertyArgs,
    skip_rm_checks: bool,
) -> eyre::Result<()> {
    let id_type = DeviceIdentifierType::from_flag(&args.device_id_or_alias, &args.force_id_type)?;
    let proto = resolve_proto_interface(
        client,
        realm,
        &args.device_id_or_alias,
        id_type,
        &args.interface_name,
        "properties",
        skip_rm_checks,
    )
    .await?;

    if proto.interface_type != InterfaceType::Properties {
        return Err(eyre!("invalid command, use publish-datastream"));
    }
    if let Some(Ownership::Device) = proto.ownership {
        return Err(eyre!(
            "cannot unset property on device-owned interface {}",
            proto.name
        ));
    }

    client
        .unset_property(
            realm,
            &args.device_id_or_alias,
            id_type,
            &args.interface_name,
            &args.path,
        )
        .await?;
    println!("ok");
    Ok(())
}

async fn handle_aliases(cmd: AliasesCmd, client: &AstarteClient, realm: &str) -> eyre::Result<()> {
    match cmd.command {
        AliasesSubcommand::List { device_id: id } => {
            if !device_id::is_valid(&id) {
                return Err(eyre!("{id} is not a valid Astarte Device ID"));
            }
            let aliases = client.list_device_aliases(realm, &id).await?;
            for (tag, alias) in aliases {
                println!("{tag}: {alias}");
            }
            Ok(())
        }
        AliasesSubcommand::Add {
            device_id: id,
            alias_kv,
        } => {
            if !device_id::is_valid(&id) {
                return Err(eyre!("{id} is not a valid Astarte Device ID"));
            }
            let parts: Vec<&str> = alias_kv.split('=').collect();
            if parts.len() != 2 {
                return Err(eyre!("Alias should be in the form <alias-tag>=<alias>"));
            }
            client
                .add_device_alias(realm, &id, parts[0], parts[1])
                .await?;
            println!("ok");
            Ok(())
        }
        AliasesSubcommand::Remove {
            device_id: id,
            alias_tag,
        } => {
            if !device_id::is_valid(&id) {
                return Err(eyre!("{id} is not a valid Astarte Device ID"));
            }
            client.delete_device_alias(realm, &id, &alias_tag).await?;
            println!("ok");
            Ok(())
        }
    }
}

async fn handle_attributes(
    cmd: AttributesCmd,
    client: &AstarteClient,
    realm: &str,
) -> eyre::Result<()> {
    match cmd.command {
        AttributesSubcommand::List {
            device_id_or_alias,
            force_id_type,
        } => {
            let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
            let attrs = client
                .list_device_attributes(realm, &device_id_or_alias, id_type)
                .await?;
            for (k, v) in attrs {
                println!("{k}: {v}");
            }
            Ok(())
        }
        AttributesSubcommand::Set {
            device_id_or_alias,
            attribute_kv,
            force_id_type,
        } => {
            let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
            let parts: Vec<&str> = attribute_kv.split('=').collect();
            if parts.len() != 2 {
                return Err(eyre!("Attributes should be in the form <key>=<value>"));
            }
            client
                .set_device_attribute(realm, &device_id_or_alias, id_type, parts[0], parts[1])
                .await?;
            println!("ok");
            Ok(())
        }
        AttributesSubcommand::Remove {
            device_id_or_alias,
            key,
            force_id_type,
        } => {
            let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
            client
                .delete_device_attribute(realm, &device_id_or_alias, id_type, &key)
                .await?;
            println!("ok");
            Ok(())
        }
    }
}
