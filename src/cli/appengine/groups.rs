//! `cleactl appengine groups` subcommands.

use clap::{Args, Subcommand};

use crate::api::AstarteClient;
use crate::api::appengine::DeviceIdentifierType;

#[derive(Debug, Args)]
pub struct GroupsCmd {
    #[command(subcommand)]
    pub command: GroupsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum GroupsSubcommand {
    /// List groups
    List,
    /// Create a group (<group_name> <comma_separated_devices>)
    Create {
        group_name: String,
        #[arg(value_delimiter = ',')]
        device_list: Vec<String>,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
    /// Manage devices inside a group
    #[command(alias = "device")]
    Devices(GroupDevicesCmd),
}

#[derive(Debug, Args)]
pub struct GroupDevicesCmd {
    #[command(subcommand)]
    pub command: GroupDevicesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum GroupDevicesSubcommand {
    /// List devices in a group
    List { group_name: String },
    /// Add a device to a group
    Add {
        group_name: String,
        device_id_or_alias: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
    /// Remove a device from a group
    Remove {
        group_name: String,
        device_id_or_alias: String,
        #[arg(long = "force-id-type", default_value = "")]
        force_id_type: String,
    },
}

pub async fn handle_groups(
    cmd: GroupsCmd,
    client: &AstarteClient,
    realm: &str,
) -> eyre::Result<()> {
    match cmd.command {
        GroupsSubcommand::List => {
            let groups = client.list_groups(realm).await?;
            println!("[{}]", groups.join(" "));
            Ok(())
        }
        GroupsSubcommand::Create {
            group_name,
            device_list,
            force_id_type,
        } => {
            let mut device_ids = Vec::with_capacity(device_list.len());
            for item in &device_list {
                let id_type = DeviceIdentifierType::from_flag(item, &force_id_type)?;
                let resolved = resolve_device_id(client, realm, item, id_type).await?;
                device_ids.push(resolved);
            }
            client.create_group(realm, &group_name, &device_ids).await?;
            println!("ok");
            Ok(())
        }
        GroupsSubcommand::Devices(dc) => match dc.command {
            GroupDevicesSubcommand::List { group_name } => {
                let mut all_devices = Vec::new();
                let mut token: Option<String> = None;
                loop {
                    let (page, next) = client
                        .list_group_devices_page(realm, &group_name, 100, token.as_deref())
                        .await?;
                    all_devices.extend(page);
                    token = next;
                    if token.is_none() {
                        break;
                    }
                }
                println!("[{}]", all_devices.join(" "));
                Ok(())
            }
            GroupDevicesSubcommand::Add {
                group_name,
                device_id_or_alias,
                force_id_type,
            } => {
                let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
                let device_id =
                    resolve_device_id(client, realm, &device_id_or_alias, id_type).await?;
                client
                    .add_device_to_group(realm, &group_name, &device_id)
                    .await?;
                println!("ok");
                Ok(())
            }
            GroupDevicesSubcommand::Remove {
                group_name,
                device_id_or_alias,
                force_id_type,
            } => {
                let id_type = DeviceIdentifierType::from_flag(&device_id_or_alias, &force_id_type)?;
                let device_id =
                    resolve_device_id(client, realm, &device_id_or_alias, id_type).await?;
                client
                    .remove_device_from_group(realm, &group_name, &device_id)
                    .await?;
                println!("ok");
                Ok(())
            }
        },
    }
}

async fn resolve_device_id(
    client: &AstarteClient,
    realm: &str,
    identifier: &str,
    id_type: DeviceIdentifierType,
) -> eyre::Result<String> {
    match id_type.resolve(identifier) {
        DeviceIdentifierType::Alias => client.get_device_id_from_alias(realm, identifier).await,
        DeviceIdentifierType::DeviceId => Ok(identifier.to_string()),
        DeviceIdentifierType::Autodiscover => unreachable!(),
    }
}
