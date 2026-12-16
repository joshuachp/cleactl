//! Integration tests for API client (mockito), CR migration, kubeconfig client, and CLI parsing.

use std::collections::{BTreeMap, HashMap};

use clap::{CommandFactory, Parser};
use mockito::Server;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use cleactl::api::appengine::{
    DeviceIdentifierType, flatten_individual_snapshot_tree, flatten_object_snapshot_tree,
    flatten_properties_tree,
};
use cleactl::api::housekeeping::CreateRealmRequest;
use cleactl::api::{AstarteClient, CurlPrintedError, ServiceUrls};
use cleactl::cli::cluster::kube::KubeClient;
use cleactl::cli::cluster::migrate_from_file;
use cleactl::cli::cluster::migration::v1alpha3_to_v2alpha1::run_conversion;
use cleactl::cli::utils_cmd::{JwtApiType, UtilsSubcommand};
use cleactl::cli::{Cli, RootSubcommand};
use cleactl::config::yaml::parse_yaml_to_json;
use cleactl::models::trigger::AstarteTrigger;

fn make_client(base_url: &str, to_curl: bool) -> AstarteClient {
    let urls = ServiceUrls::from_config(base_url, "", "", "", "").unwrap();
    AstarteClient::new(urls, "test-jwt", false, to_curl).unwrap()
}

#[tokio::test]
async fn test_housekeeping_endpoints() {
    let mut server = Server::new_async().await;
    let client = make_client(&server.url(), false);

    let m_list = server
        .mock("GET", "/housekeeping/v1/realms")
        .match_header("authorization", "Bearer test-jwt")
        .with_status(200)
        .with_body(r#"{"data":["realm_a","realm_b"]}"#)
        .create_async()
        .await;

    let m_get = server
        .mock("GET", "/housekeeping/v1/realms/realm_a")
        .match_header("authorization", "Bearer test-jwt")
        .with_status(200)
        .with_body(r#"{"data":{"realm_name":"realm_a","jwt_public_key_pem":"PEM","replication_class":"SimpleStrategy","replication_factor":1}}"#)
        .create_async()
        .await;

    let m_create = server
        .mock("POST", "/housekeeping/v1/realms")
        .match_header("authorization", "Bearer test-jwt")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "data": {
                "realm_name": "new_realm",
                "jwt_public_key_pem": "PUB_PEM",
                "replication_class": "NetworkTopologyStrategy",
                "datacenter_replication_factors": { "dc1": 3 }
            }
        })))
        .with_status(201)
        .create_async()
        .await;

    assert_eq!(
        client.list_realms().await.unwrap(),
        vec!["realm_a", "realm_b"]
    );
    let details = client.get_realm("realm_a").await.unwrap();
    assert_eq!(details.realm_name, "realm_a");
    assert_eq!(details.replication_factor, Some(1));

    let mut dcs = BTreeMap::new();
    dcs.insert("dc1".to_string(), 3);
    client
        .create_realm(CreateRealmRequest {
            realm_name: "new_realm".into(),
            jwt_public_key_pem: "PUB_PEM".into(),
            replication_class: Some("NetworkTopologyStrategy".into()),
            replication_factor: None,
            datacenter_replication_factors: Some(dcs),
        })
        .await
        .unwrap();

    m_list.assert_async().await;
    m_get.assert_async().await;
    m_create.assert_async().await;
}

#[tokio::test]
async fn test_pairing_and_to_curl() {
    let mut server = Server::new_async().await;
    let client = make_client(&server.url(), false);

    let m_reg = server
        .mock("POST", "/pairing/v1/myrealm/agent/devices")
        .match_body(r#"{"data":{"hw_id":"AJInS0w3VpWpuOqkXhgZdA"}}"#)
        .with_status(201)
        .with_body(r#"{"data":{"credentials_secret":"super-secret"}}"#)
        .create_async()
        .await;

    let m_unreg = server
        .mock(
            "DELETE",
            "/pairing/v1/myrealm/agent/devices/AJInS0w3VpWpuOqkXhgZdA",
        )
        .with_status(204)
        .create_async()
        .await;

    let secret = client
        .register_device("myrealm", "AJInS0w3VpWpuOqkXhgZdA")
        .await
        .unwrap();
    assert_eq!(secret, "super-secret");
    client
        .unregister_device("myrealm", "AJInS0w3VpWpuOqkXhgZdA")
        .await
        .unwrap();

    m_reg.assert_async().await;
    m_unreg.assert_async().await;

    // --to-curl should NOT execute HTTP request and should return CurlPrintedError
    let curl_client = make_client(&server.url(), true);
    let err = curl_client
        .register_device("myrealm", "AJInS0w3VpWpuOqkXhgZdA")
        .await
        .unwrap_err();
    assert!(err.downcast_ref::<CurlPrintedError>().is_some());
}

#[tokio::test]
async fn test_realm_management_endpoints() {
    let mut server = Server::new_async().await;
    let client = make_client(&server.url(), false);

    let m_ifaces = server
        .mock("GET", "/realmmanagement/v1/r/interfaces")
        .with_status(200)
        .with_body(r#"{"data":["com.example.Test"]}"#)
        .create_async()
        .await;
    let m_vers = server
        .mock("GET", "/realmmanagement/v1/r/interfaces/com.example.Test")
        .with_status(200)
        .with_body(r#"{"data":[0,1]}"#)
        .create_async()
        .await;
    let m_install = server
        .mock(
            "POST",
            "/realmmanagement/v1/r/interfaces?async_operation=false",
        )
        .with_status(201)
        .create_async()
        .await;
    let m_update = server
        .mock(
            "PUT",
            "/realmmanagement/v1/r/interfaces/com.example.Test/0?async_operation=false",
        )
        .with_status(204)
        .create_async()
        .await;
    let m_del = server
        .mock(
            "DELETE",
            "/realmmanagement/v1/r/interfaces/com.example.Test/0",
        )
        .with_status(204)
        .create_async()
        .await;

    let m_trig_install = server
        .mock("POST", "/realmmanagement/v1/r/triggers")
        .with_status(201)
        .create_async()
        .await;
    let m_trig_list = server
        .mock("GET", "/realmmanagement/v1/r/triggers")
        .with_status(200)
        .with_body(r#"{"data":["t1"]}"#)
        .create_async()
        .await;
    let m_trig_del = server
        .mock("DELETE", "/realmmanagement/v1/r/triggers/t1")
        .with_status(204)
        .create_async()
        .await;

    let m_pol_list = server
        .mock("GET", "/realmmanagement/v1/r/policies")
        .with_status(200)
        .with_body(r#"{"data":["p1"]}"#)
        .create_async()
        .await;
    let m_pol_get = server
        .mock("GET", "/realmmanagement/v1/r/policies/p1")
        .with_status(200)
        .with_body(r#"{"data":{"name":"p1","maximum_capacity":100}}"#)
        .create_async()
        .await;
    let m_pol_install = server
        .mock("POST", "/realmmanagement/v1/r/policies")
        .with_status(201)
        .create_async()
        .await;
    let m_pol_del = server
        .mock("DELETE", "/realmmanagement/v1/r/policies/p1")
        .with_status(204)
        .create_async()
        .await;

    assert_eq!(
        client.list_interfaces("r").await.unwrap(),
        vec!["com.example.Test"]
    );
    assert_eq!(
        client
            .list_interface_major_versions("r", "com.example.Test")
            .await
            .unwrap(),
        vec![0, 1]
    );
    client
        .install_interface(
            "r",
            &serde_json::json!({"interface_name": "com.example.Test"}),
        )
        .await
        .unwrap();
    client
        .update_interface(
            "r",
            "com.example.Test",
            0,
            &serde_json::json!({"interface_name": "com.example.Test"}),
        )
        .await
        .unwrap();
    client
        .delete_interface("r", "com.example.Test", 0)
        .await
        .unwrap();

    let trig = AstarteTrigger::parse_str(
        r#"{
            "name": "t1",
            "action": {"http_url": "https://example.com/hook"},
            "simple_triggers": [{"type": "device_trigger", "on": "device_connected"}]
        }"#,
    )
    .unwrap();
    client.install_trigger("r", &trig).await.unwrap();
    assert_eq!(client.list_triggers("r").await.unwrap(), vec!["t1"]);
    client.delete_trigger("r", "t1").await.unwrap();

    assert_eq!(client.list_trigger_policies("r").await.unwrap(), vec!["p1"]);
    assert_eq!(
        client.get_trigger_policy("r", "p1").await.unwrap()["name"],
        "p1"
    );
    client
        .install_trigger_policy("r", &serde_json::json!({"name":"p1"}))
        .await
        .unwrap();
    client.delete_trigger_policy("r", "p1").await.unwrap();

    m_ifaces.assert_async().await;
    m_vers.assert_async().await;
    m_install.assert_async().await;
    m_update.assert_async().await;
    m_del.assert_async().await;
    m_trig_install.assert_async().await;
    m_trig_list.assert_async().await;
    m_trig_del.assert_async().await;
    m_pol_list.assert_async().await;
    m_pol_get.assert_async().await;
    m_pol_install.assert_async().await;
    m_pol_del.assert_async().await;
}

#[tokio::test]
async fn test_appengine_endpoints_and_pagination() {
    let mut server = Server::new_async().await;
    let client = make_client(&server.url(), false);

    // Paginated device list
    let m_p1 = server
        .mock("GET", "/appengine/v1/r/devices?limit=100&details=false")
        .with_status(200)
        .with_body(r#"{"data":["AJInS0w3VpWpuOqkXhgZdA"],"links":{"next":"/v1/r/devices?limit=100&from_token=tok2"}}"#)
        .create_async()
        .await;
    let m_p2 = server
        .mock(
            "GET",
            "/appengine/v1/r/devices?limit=100&details=false&from_token=tok2",
        )
        .with_status(200)
        .with_body(r#"{"data":["dvt9mLDaWb2vW7bdBJwKCg"]}"#)
        .create_async()
        .await;

    let (d1, next) = client.list_devices_id_page("r", 100, None).await.unwrap();
    assert_eq!(d1, vec!["AJInS0w3VpWpuOqkXhgZdA"]);
    assert_eq!(next.as_deref(), Some("tok2"));
    let (d2, next2) = client
        .list_devices_id_page("r", 100, next.as_deref())
        .await
        .unwrap();
    assert_eq!(d2, vec!["dvt9mLDaWb2vW7bdBJwKCg"]);
    assert!(next2.is_none());

    // Merge-patch headers on alias / attribute / credentials_inhibited
    let m_alias = server
        .mock("PATCH", "/appengine/v1/r/devices/AJInS0w3VpWpuOqkXhgZdA")
        .match_header("content-type", "application/merge-patch+json")
        .match_body(r#"{"data":{"aliases":{"name":"sensor-1"}}}"#)
        .with_status(200)
        .create_async()
        .await;

    let m_attr = server
        .mock("PATCH", "/appengine/v1/r/devices-by-alias/my-alias")
        .match_header("content-type", "application/merge-patch+json")
        .match_body(r#"{"data":{"attributes":{"env":"prod"}}}"#)
        .with_status(200)
        .create_async()
        .await;

    let m_inhib = server
        .mock("PATCH", "/appengine/v1/r/devices/AJInS0w3VpWpuOqkXhgZdA")
        .match_header("content-type", "application/merge-patch+json")
        .match_body(r#"{"data":{"credentials_inhibited":true}}"#)
        .with_status(200)
        .create_async()
        .await;

    // Group with '/' properly percent-encoded in path segment
    let m_group_devs = server
        .mock(
            "GET",
            "/appengine/v1/r/groups/org%2Fteam/devices?limit=100&details=false",
        )
        .with_status(200)
        .with_body(r#"{"data":["AJInS0w3VpWpuOqkXhgZdA"]}"#)
        .create_async()
        .await;

    let m_stats = server
        .mock("GET", "/appengine/v1/r/stats/devices")
        .with_status(200)
        .with_body(r#"{"data":{"total_devices":10,"connected_devices":4}}"#)
        .create_async()
        .await;

    let m_send = server
        .mock(
            "POST",
            "/appengine/v1/r/devices/AJInS0w3VpWpuOqkXhgZdA/interfaces/com.ex.Stream/s1/val",
        )
        .match_body(r#"{"data":42}"#)
        .with_status(200)
        .create_async()
        .await;

    let m_set_prop = server
        .mock(
            "PUT",
            "/appengine/v1/r/devices/AJInS0w3VpWpuOqkXhgZdA/interfaces/com.ex.Props/p1",
        )
        .match_body(r#"{"data":"abc"}"#)
        .with_status(200)
        .create_async()
        .await;

    let m_unset_prop = server
        .mock(
            "DELETE",
            "/appengine/v1/r/devices/AJInS0w3VpWpuOqkXhgZdA/interfaces/com.ex.Props/p1",
        )
        .with_status(204)
        .create_async()
        .await;

    client
        .add_device_alias("r", "AJInS0w3VpWpuOqkXhgZdA", "name", "sensor-1")
        .await
        .unwrap();
    client
        .set_device_attribute(
            "r",
            "my-alias",
            DeviceIdentifierType::Autodiscover,
            "env",
            "prod",
        )
        .await
        .unwrap();
    client
        .set_device_inhibited(
            "r",
            "AJInS0w3VpWpuOqkXhgZdA",
            DeviceIdentifierType::DeviceId,
            true,
        )
        .await
        .unwrap();

    let (gdevs, _) = client
        .list_group_devices_page("r", "org/team", 100, None)
        .await
        .unwrap();
    assert_eq!(gdevs, vec!["AJInS0w3VpWpuOqkXhgZdA"]);

    let stats = client.get_devices_stats("r").await.unwrap();
    assert_eq!(stats.total_devices, 10);
    assert_eq!(stats.connected_devices, 4);

    client
        .send_datastream(
            "r",
            "AJInS0w3VpWpuOqkXhgZdA",
            DeviceIdentifierType::DeviceId,
            "com.ex.Stream",
            "/s1/val",
            &serde_json::json!(42),
        )
        .await
        .unwrap();
    client
        .set_property(
            "r",
            "AJInS0w3VpWpuOqkXhgZdA",
            DeviceIdentifierType::DeviceId,
            "com.ex.Props",
            "/p1",
            &serde_json::json!("abc"),
        )
        .await
        .unwrap();
    client
        .unset_property(
            "r",
            "AJInS0w3VpWpuOqkXhgZdA",
            DeviceIdentifierType::DeviceId,
            "com.ex.Props",
            "/p1",
        )
        .await
        .unwrap();

    m_p1.assert_async().await;
    m_p2.assert_async().await;
    m_alias.assert_async().await;
    m_attr.assert_async().await;
    m_inhib.assert_async().await;
    m_group_devs.assert_async().await;
    m_stats.assert_async().await;
    m_send.assert_async().await;
    m_set_prop.assert_async().await;
    m_unset_prop.assert_async().await;
}

#[test]
fn test_snapshot_tree_flattening() {
    let props_raw = serde_json::json!({"s1": {"name": "room", "enabled": true}});
    let mut props_map = HashMap::new();
    flatten_properties_tree(&props_raw, "", &mut props_map);
    assert_eq!(props_map["/s1/name"], "room");
    assert_eq!(props_map["/s1/enabled"], true);

    let ind_raw = serde_json::json!({
        "s1": {
            "val": { "value": 23.5, "timestamp": "2024-01-01T00:00:00Z" }
        }
    });
    let mut ind_map = HashMap::new();
    flatten_individual_snapshot_tree(&ind_raw, "", &mut ind_map);
    assert_eq!(ind_map["/s1/val"].value, 23.5);

    let obj_raw = serde_json::json!({
        "s1": {
            "timestamp": "2024-01-01T00:00:00Z",
            "lat": 45.0,
            "lon": 9.0
        }
    });
    let mut obj_map = HashMap::new();
    flatten_object_snapshot_tree(&obj_raw, "", &mut obj_map);
    assert_eq!(obj_map["/s1"].values["lat"], 45.0);
}

#[test]
fn test_v1alpha3_to_v2alpha1_conversion_and_file_migration() {
    let cr_yaml = r#"
apiVersion: api.astarte-platform.org/v1alpha3
kind: Astarte
metadata:
  name: my-astarte
  namespace: astarte
  resourceVersion: "123"
  labels:
    app: astarte
spec:
  version: "1.2.0"
  rbac: true
  astarteSystemKeyspace:
    replicationFactor: 3
    replicationStrategy: NetworkTopologyStrategy
  cassandra:
    deploy: false
    nodes: "db1:9042,db2"
    connection:
      poolSize: 10
      secret:
        name: cass-secret
      sslConfiguration:
        enabled: true
  rabbitmq:
    deploy: false
    connection:
      host: rmq.local
      secret:
        name: rmq-secret
      sslConfiguration:
        enabled: false
  vernemq:
    deploy: true
    replicas: 2
  cfssl:
    deploy: true
    csrRootCa:
      CN: Astarte Root CA
      ca:
        expiry: 87600h
    caRootConfig:
      signing:
        default:
          expiry: 8760h
  components:
    pairing:
      api:
        replicas: 1
        resources:
          requests:
            cpu: 200m
            memory: 256Mi
        additionalEnv:
          - name: SHARED
            value: api
          - name: API_ONLY
            value: yes
      backend:
        replicas: 2
        resources:
          requests:
            cpu: 300m
            memory: 256Mi
        additionalEnv:
          - name: SHARED
            value: backend
"#;

    let cr_json = parse_yaml_to_json(cr_yaml).unwrap();
    let v2 = run_conversion(&cr_json, true).unwrap();

    assert_eq!(v2["apiVersion"], "api.astarte-platform.org/v2alpha1");
    assert_eq!(v2["kind"], "Astarte");
    assert_eq!(v2["metadata"]["name"], "my-astarte");
    assert_eq!(v2["metadata"]["namespace"], "astarte");
    assert!(v2["metadata"].get("labels").is_none());
    assert!(v2["spec"].get("rbac").is_none());
    assert_eq!(v2["spec"]["version"], "1.2.0");

    // Cassandra
    assert_eq!(
        v2["spec"]["cassandra"]["astarteSystemKeyspace"]["replicationFactor"],
        3
    );
    assert_eq!(
        v2["spec"]["cassandra"]["connection"]["credentialsSecret"]["name"],
        "cass-secret"
    );
    assert_eq!(
        v2["spec"]["cassandra"]["connection"]["sslConfiguration"]["enable"],
        true
    );
    assert_eq!(
        v2["spec"]["cassandra"]["connection"]["nodes"][0]["host"],
        "db1"
    );
    assert_eq!(
        v2["spec"]["cassandra"]["connection"]["nodes"][1]["port"],
        9042
    );

    // RabbitMQ
    assert_eq!(v2["spec"]["rabbitmq"]["connection"]["port"], 5672);
    assert_eq!(
        v2["spec"]["rabbitmq"]["managementConnection"]["host"],
        "rmq.local"
    );
    assert_eq!(v2["spec"]["rabbitmq"]["managementConnection"]["port"], 80);

    // VerneMQ default port
    assert_eq!(v2["spec"]["vernemq"]["port"], 1883);

    // CFSSL
    assert_eq!(v2["spec"]["cfssl"]["csrRootCa"]["expiry"], "87600h");
    assert_eq!(
        v2["spec"]["cfssl"]["caRootConfig"]["signingDefault"]["expiry"],
        "8760h"
    );

    // Merged pairing component
    let pairing = &v2["spec"]["components"]["pairing"];
    assert_eq!(pairing["replicas"], 2);
    assert_eq!(pairing["resources"]["requests"]["cpu"], "500m");
    assert_eq!(pairing["resources"]["requests"]["memory"], "512Mi");

    // File migration helper
    let tmp = TempDir::new().unwrap();
    let in_file = tmp.path().join("cr.yaml");
    std::fs::write(&in_file, cr_yaml).unwrap();
    let out_dir = tmp.path().join("out");
    migrate_from_file(&in_file, &out_dir, true).unwrap();
    assert!(
        out_dir
            .join("v2alpha1")
            .join("cr-from-file")
            .join("my-astarte-v2alpha1.yaml")
            .exists()
    );
}

#[tokio::test]
async fn test_kube_client_list_v1alpha3() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock(
            "GET",
            "/apis/api.astarte-platform.org/v1alpha3/namespaces/astarte/astartes",
        )
        .match_header("authorization", "Bearer k8s-tok")
        .with_status(200)
        .with_body(r#"{"items":[{"apiVersion":"api.astarte-platform.org/v1alpha3","kind":"Astarte","metadata":{"name":"a1","namespace":"astarte"}}]}"#)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let kc_path = tmp.path().join("kubeconfig");
    let kc_yaml = format!(
        r#"
apiVersion: v1
kind: Config
current-context: test
clusters:
- name: c1
  cluster:
    server: {}
contexts:
- name: test
  context:
    cluster: c1
    user: u1
users:
- name: u1
  user:
    token: k8s-tok
"#,
        server.url()
    );
    std::fs::write(&kc_path, kc_yaml).unwrap();

    let kube = KubeClient::from_kubeconfig(&kc_path).await.unwrap();
    let items = kube.list_astarte_v1alpha3("astarte").await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["metadata"]["name"], "a1");
    mock.assert_async().await;
}

#[test]
fn test_cli_parses_all_commands_and_aliases() {
    let cases: &[&[&str]] = &[
        &["cleactl", "version"],
        &["cleactl", "utils", "completions", "bash"],
        &["cleactl", "utils", "completions", "zsh"],
        &["cleactl", "utils", "completions", "fish"],
        &["cleactl", "utils", "completions", "elvish"],
        &["cleactl", "utils", "completions", "powershell"],
        &["cleactl", "utils", "completions", "bash", "-o", "/tmp/out"],
        &["cleactl", "utils", "manpages", "/tmp/man"],
        &["cleactl", "utils", "list-commands"],
        &["cleactl", "config", "clusters", "ls"],
        &["cleactl", "config", "cluster", "show", "c1"],
        &[
            "cleactl",
            "config",
            "clusters",
            "create",
            "c1",
            "--api-url",
            "https://api.example.com",
        ],
        &["cleactl", "config", "clusters", "del", "c1"],
        &["cleactl", "config", "contexts", "ls"],
        &[
            "cleactl",
            "config",
            "context",
            "create",
            "ctx1",
            "--cluster",
            "c1",
            "-a",
        ],
        &["cleactl", "config", "current-context"],
        &["cleactl", "config", "get-current-cluster"],
        &["cleactl", "config", "use-context", "ctx1"],
        &["cleactl", "config", "export", "-o", "out.json"],
        &["cleactl", "config", "import", "out.json", "--overwrite"],
        &["cleactl", "housekeeping", "realms", "ls"],
        &[
            "cleactl",
            "housekeeping",
            "realm",
            "create",
            "r1",
            "-r",
            "3",
            "-y",
        ],
        &[
            "cleactl",
            "pairing",
            "agent",
            "register",
            "id1",
            "--compact-output",
        ],
        &["cleactl", "pairing", "agent", "unregister", "id1", "-y"],
        &["cleactl", "realm-management", "interfaces", "ls"],
        &[
            "cleactl",
            "realm-management",
            "interface",
            "sync",
            "a.json",
            "-y",
        ],
        &["cleactl", "realm-management", "triggers", "ls"],
        &[
            "cleactl",
            "realm-management",
            "trigger",
            "sync",
            "t.json",
            "--force",
        ],
        &["cleactl", "realm-management", "trigger-policies", "ls"],
        &[
            "cleactl",
            "appengine",
            "devices",
            "ls",
            "-d",
            "-f",
            "connected=true",
        ],
        &[
            "cleactl",
            "appengine",
            "device",
            "show",
            "dev1",
            "--force-id-type",
            "alias",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "data-snapshot",
            "dev1",
            "-o",
            "csv",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "get-samples",
            "dev1",
            "com.ex.Iface",
            "/v",
            "-c",
            "10",
            "--ascending",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "publish-datastream",
            "dev1",
            "com.ex.Iface",
            "/v",
            "1",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "set-property",
            "dev1",
            "com.ex.Props",
            "/p",
            "x",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "unset-property",
            "dev1",
            "com.ex.Props",
            "/p",
        ],
        &["cleactl", "appengine", "devices", "aliases", "ls", "dev1"],
        &[
            "cleactl",
            "appengine",
            "devices",
            "attributes",
            "set",
            "dev1",
            "k=v",
        ],
        &[
            "cleactl",
            "appengine",
            "devices",
            "credentials",
            "inhibit",
            "dev1",
            "true",
        ],
        &["cleactl", "appengine", "groups", "list"],
        &["cleactl", "appengine", "group", "devices", "list", "g1"],
        &["cleactl", "appengine", "stats", "devices"],
        &["cleactl", "appengine", "statistics", "device"],
        &["cleactl", "utils", "gen-keypair", "myrealm"],
        &[
            "cleactl",
            "utils",
            "gen-jwt",
            "appengine",
            "pairing",
            "-c",
            "GET::.*",
            "-e",
            "600",
        ],
        &[
            "cleactl",
            "utils",
            "gen-jwt",
            "all-realm-apis",
            "-c",
            "appengine:GET::.*,pairing:POST::.*",
        ],
        &["cleactl", "utils", "show-jwt-claims", "a.b.c", "-p"],
        &["cleactl", "utils", "device-id", "generate-random"],
        &["cleactl", "utils", "interfaces", "validate", "i.json"],
        &["cleactl", "utils", "triggers", "validate", "t.json"],
        &[
            "cleactl",
            "cluster",
            "instances",
            "migrate",
            "api",
            "v2alpha1",
            "--convert-from-file",
            "cr.yaml",
            "--non-interactive",
        ],
    ];

    for argv in cases {
        Cli::try_parse_from(*argv).unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
    }
}

#[test]
fn test_cli_gen_jwt_value_enum_parsing_and_help() {
    let valid_mappings = [
        ("housekeeping", JwtApiType::Housekeeping),
        ("realm-management", JwtApiType::RealmManagement),
        ("pairing", JwtApiType::Pairing),
        ("appengine", JwtApiType::AppEngine),
        ("channels", JwtApiType::Channels),
        ("flow", JwtApiType::Flow),
        ("all-realm-apis", JwtApiType::AllRealmApis),
    ];

    for (raw, expected) in valid_mappings {
        let parsed = Cli::try_parse_from(["cleactl", "utils", "gen-jwt", raw]).unwrap();
        match parsed.command {
            RootSubcommand::Utils(u) => match u.command {
                UtilsSubcommand::GenJwt { types, .. } => assert_eq!(types, vec![expected]),
                other => panic!("expected GenJwt, got {other:?}"),
            },
            other => panic!("expected Utils, got {other:?}"),
        }
    }

    for argv in [
        vec![
            "cleactl",
            "utils",
            "gen-jwt",
            "all-realm-apis",
            "-k",
            "realm.key",
            "-e",
            "0",
            "-c",
            "appengine:GET::.*",
            "-c",
            "pairing:POST::.*",
        ],
        vec![
            "cleactl",
            "utils",
            "gen-jwt",
            "all-realm-apis",
            "-k",
            "realm.key",
            "-e",
            "0",
            "-c",
            "appengine:GET::.*,pairing:POST::.*",
        ],
    ] {
        let parsed = Cli::try_parse_from(argv).unwrap();
        match parsed.command {
            RootSubcommand::Utils(u) => match u.command {
                UtilsSubcommand::GenJwt {
                    types,
                    private_key,
                    claims,
                    expiry,
                } => {
                    assert_eq!(types, vec![JwtApiType::AllRealmApis]);
                    assert_eq!(private_key, "realm.key");
                    assert_eq!(
                        claims,
                        vec![
                            "appengine:GET::.*".to_string(),
                            "pairing:POST::.*".to_string()
                        ]
                    );
                    assert_eq!(expiry, 0);
                }
                other => panic!("expected GenJwt, got {other:?}"),
            },
            other => panic!("expected Utils, got {other:?}"),
        }
    }

    let invalid_err = Cli::try_parse_from(["cleactl", "utils", "gen-jwt", "invalid-type"])
        .unwrap_err()
        .to_string();
    assert!(
        invalid_err.contains("all-realm-apis"),
        "expected 'all-realm-apis' in parse error: {invalid_err}"
    );
    assert!(
        invalid_err.contains("flow"),
        "expected 'flow' in parse error: {invalid_err}"
    );

    assert!(Cli::try_parse_from(["cleactl", "utils", "gen-jwt"]).is_err());

    let mut cmd = Cli::command();
    let gen_jwt = cmd
        .find_subcommand_mut("utils")
        .unwrap()
        .find_subcommand_mut("gen-jwt")
        .unwrap();
    let help = gen_jwt.render_long_help().to_string();
    for expected in [
        "all-realm-apis",
        "housekeeping",
        "realm-management",
        "pairing",
        "appengine",
        "channels",
        "flow",
        "cleactl utils gen-jwt all-realm-apis",
    ] {
        assert!(
            help.contains(expected),
            "expected '{expected}' in gen-jwt long help:\n{help}"
        );
    }
}

#[tokio::test]
async fn test_utils_completions_and_manpages_generation() {
    let dir = TempDir::new().unwrap();

    for (shell_arg, expected_file) in [
        ("bash", "cleactl.bash"),
        ("zsh", "_cleactl"),
        ("fish", "cleactl.fish"),
    ] {
        let out_dir = dir.path().join(format!("comp_{shell_arg}"));
        let cli = Cli::try_parse_from([
            "cleactl",
            "utils",
            "completions",
            shell_arg,
            "-o",
            out_dir.to_str().unwrap(),
        ])
        .unwrap();
        cleactl::cli::run(cli).await.unwrap();

        let generated = std::fs::read_to_string(out_dir.join(expected_file)).unwrap();
        assert!(
            !generated.is_empty(),
            "expected non-empty completion file {expected_file}"
        );
        assert!(
            generated.contains("cleactl"),
            "expected 'cleactl' in {expected_file}"
        );
    }

    let man_dir = dir.path().join("man");
    let cli =
        Cli::try_parse_from(["cleactl", "utils", "manpages", man_dir.to_str().unwrap()]).unwrap();
    cleactl::cli::run(cli).await.unwrap();

    for page in ["cleactl.1", "cleactl-appengine.1", "cleactl-utils.1"] {
        let content = std::fs::read_to_string(man_dir.join(page))
            .unwrap_or_else(|e| panic!("missing manpage {page}: {e}"));
        assert!(
            content.contains(".TH"),
            "expected ROFF '.TH' header in {page}"
        );
    }
    assert!(
        !man_dir.join("cleactl-external.1").exists(),
        "external subcommand should not produce a manpage"
    );
}

#[test]
fn test_cli_external_subcommand_parsing() {
    use std::ffi::OsString;

    // Flags after the external subcommand name must not be intercepted as global flags.
    let parsed = Cli::try_parse_from([
        "cleactl",
        "kubernetes",
        "get",
        "pods",
        "--help",
        "-t",
        "custom",
        "--context",
        "other",
    ])
    .unwrap();
    assert_eq!(parsed.token, None);
    assert_eq!(parsed.context, None);
    match parsed.command {
        RootSubcommand::External(args) => {
            assert_eq!(
                args,
                vec![
                    OsString::from("kubernetes"),
                    OsString::from("get"),
                    OsString::from("pods"),
                    OsString::from("--help"),
                    OsString::from("-t"),
                    OsString::from("custom"),
                    OsString::from("--context"),
                    OsString::from("other"),
                ]
            );
        }
        other => panic!("expected External, got {other:?}"),
    }

    // Global flags before the external subcommand name are parsed on Cli.
    let parsed_globals = Cli::try_parse_from([
        "cleactl",
        "--context",
        "prod",
        "--config-dir",
        "/tmp/cfg",
        "-u",
        "https://api.example.com",
        "-t",
        "tok",
        "--ignore-ssl-errors",
        "kubernetes",
        "--flag",
    ])
    .unwrap();
    assert_eq!(parsed_globals.context.as_deref(), Some("prod"));
    assert_eq!(parsed_globals.config_dir.as_deref(), Some("/tmp/cfg"));
    assert_eq!(
        parsed_globals.astarte_url.as_deref(),
        Some("https://api.example.com")
    );
    assert_eq!(parsed_globals.token.as_deref(), Some("tok"));
    assert!(parsed_globals.ignore_ssl_errors);
    match parsed_globals.command {
        RootSubcommand::External(args) => {
            assert_eq!(
                args,
                vec![OsString::from("kubernetes"), OsString::from("--flag")]
            );
        }
        other => panic!("expected External, got {other:?}"),
    }

    // Built-in subcommands still take precedence over External.
    let version = Cli::try_parse_from(["cleactl", "version"]).unwrap();
    assert!(matches!(version.command, RootSubcommand::Version));
}

#[cfg(unix)]
#[test]
fn test_external_subcommand_execution_and_list_commands() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let dir = TempDir::new().unwrap();
    let k8s_path = dir.path().join("cleactl-kubernetes");
    std::fs::write(
        &k8s_path,
        r#"#!/bin/sh
echo "COUNT=$#"
echo "ARGS=$*"
echo "CFG=$ASTARTE_CONFIG_DIR"
echo "CTX=$ASTARTE_CONTEXT"
echo "URL=$ASTARTECTL_URL"
echo "TOK=$ASTARTECTL_TOKEN"
echo "SSL=$ASTARTECTL_IGNORE_SSL_ERRORS"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&k8s_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let fail_path = dir.path().join("cleactl-fail");
    std::fs::write(&fail_path, "#!/bin/sh\necho \"boom\" >&2\nexit 42\n").unwrap();
    std::fs::set_permissions(&fail_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut path_entries = vec![dir.path().to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        path_entries.extend(std::env::split_paths(&existing));
    }
    let test_path = std::env::join_paths(path_entries).unwrap();
    let bin = env!("CARGO_BIN_EXE_cleactl");

    // 1. Successful execution with global flags and verbatim trailing args.
    let ok_out = Command::new(bin)
        .env("PATH", &test_path)
        .args([
            "--context",
            "prod",
            "--config-dir",
            "/tmp/c",
            "-u",
            "https://api.example.com",
            "-t",
            "tok",
            "--ignore-ssl-errors",
            "kubernetes",
            "get",
            "pods",
            "--help",
        ])
        .output()
        .unwrap();
    assert_eq!(ok_out.status.code(), Some(0));
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(ok_stdout.contains("COUNT=3\n"), "stdout: {ok_stdout}");
    assert!(
        ok_stdout.contains("ARGS=get pods --help\n"),
        "stdout: {ok_stdout}"
    );
    assert!(ok_stdout.contains("CFG=/tmp/c\n"), "stdout: {ok_stdout}");
    assert!(ok_stdout.contains("CTX=prod\n"), "stdout: {ok_stdout}");
    assert!(
        ok_stdout.contains("URL=https://api.example.com\n"),
        "stdout: {ok_stdout}"
    );
    assert!(ok_stdout.contains("TOK=tok\n"), "stdout: {ok_stdout}");
    assert!(ok_stdout.contains("SSL=true\n"), "stdout: {ok_stdout}");

    // 2. Non-zero exit code is propagated silently without Error: prefix.
    let fail_out = Command::new(bin)
        .env("PATH", &test_path)
        .arg("fail")
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(42));
    let fail_stderr = String::from_utf8_lossy(&fail_out.stderr);
    assert!(fail_stderr.contains("boom"), "stderr: {fail_stderr}");
    assert!(
        !fail_stderr.contains("Error:"),
        "expected silent exit code propagation, got stderr: {fail_stderr}"
    );

    // 3. Missing external subcommand reports a helpful error.
    let missing_out = Command::new(bin)
        .env("PATH", &test_path)
        .arg("does-not-exist")
        .output()
        .unwrap();
    assert!(!missing_out.status.success());
    let missing_stderr = String::from_utf8_lossy(&missing_out.stderr);
    assert!(
        missing_stderr.contains("cleactl-does-not-exist"),
        "stderr: {missing_stderr}"
    );

    // 4. `cleactl utils list-commands` lists built-ins and discovered external commands.
    let list_out = Command::new(bin)
        .env("PATH", &test_path)
        .args(["utils", "list-commands"])
        .output()
        .unwrap();
    assert_eq!(list_out.status.code(), Some(0));
    let list_stdout = String::from_utf8_lossy(&list_out.stdout);
    for expected in [
        "appengine",
        "utils",
        "version",
        "built-in",
        "kubernetes",
        "external",
    ] {
        assert!(
            list_stdout.contains(expected),
            "expected '{expected}' in list-commands output:\n{list_stdout}"
        );
    }
    assert!(
        list_stdout.contains(k8s_path.to_str().unwrap()),
        "expected '{}' in list-commands output:\n{list_stdout}",
        k8s_path.display()
    );
}
