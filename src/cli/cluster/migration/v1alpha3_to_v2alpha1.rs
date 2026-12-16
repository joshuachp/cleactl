//! Migration of Astarte CustomResources from `api.astarte-platform.org/v1alpha3`
//! to `api.astarte-platform.org/v2alpha1`.

use std::io::{self, Write};

use eyre::eyre;
use serde_json::{Map, Value};
use tracing::{error, info, warn};

use super::{
    copy_if_exists, get_nested, merge_additional_env, parse_cassandra_str_nodes, set_nested,
    sum_resource_requirements,
};

const CLUSTERED_RESOURCE_FIELDS: &[&str] = &[
    "deploy",
    "replicas",
    "antiAffinity",
    "customAffinity",
    "deploymentStrategy",
    "version",
    "image",
    "resources",
    "additionalEnv",
    "podLabels",
    "autoscaler",
    "priorityClass",
];

const API_SPEC_FIELDS: &[&str] = &[
    "deploy",
    "replicas",
    "antiAffinity",
    "customAffinity",
    "deploymentStrategy",
    "version",
    "image",
    "resources",
    "additionalEnv",
    "podLabels",
    "autoscaler",
    "priorityClass",
    "disableAuthentication",
];

/// Converts an Astarte `v1alpha3` CR JSON object to `v2alpha1`.
pub fn run_conversion(old_cr: &Value, non_interactive: bool) -> eyre::Result<Value> {
    let old_obj = old_cr
        .as_object()
        .ok_or_else(|| eyre!("Astarte CR must be an object"))?;

    let api_version = old_obj
        .get("apiVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| eyre!("missing apiVersion in CR"))?;
    if api_version != "api.astarte-platform.org/v1alpha3" {
        return Err(eyre!(
            "unsupported apiVersion '{api_version}', expected 'api.astarte-platform.org/v1alpha3'"
        ));
    }

    let kind = old_obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| eyre!("missing kind in CR"))?;
    if kind != "Astarte" {
        return Err(eyre!("unsupported kind '{kind}', expected 'Astarte'"));
    }

    let name = get_nested(old_obj, &["metadata", "name"])
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| eyre!("missing metadata.name in CR"))?;

    let mut new_cr = Map::new();
    new_cr.insert(
        "apiVersion".to_string(),
        Value::String("api.astarte-platform.org/v2alpha1".to_string()),
    );
    new_cr.insert("kind".to_string(), Value::String("Astarte".to_string()));

    let mut metadata = Map::new();
    metadata.insert("name".to_string(), Value::String(name.to_string()));
    if let Some(ns_val) = get_nested(old_obj, &["metadata", "namespace"]) {
        let ns = ns_val
            .as_str()
            .ok_or_else(|| eyre!("metadata.namespace must be a string"))?;
        metadata.insert("namespace".to_string(), Value::String(ns.to_string()));
    }
    new_cr.insert("metadata".to_string(), Value::Object(metadata));

    if let Some(old_spec) = old_obj.get("spec").and_then(Value::as_object) {
        let converted_spec = convert_spec(old_spec, non_interactive);
        new_cr.insert("spec".to_string(), Value::Object(converted_spec));
    }

    Ok(Value::Object(new_cr))
}

fn convert_spec(old_spec: &Map<String, Value>, non_interactive: bool) -> Map<String, Value> {
    let mut new_spec = Map::new();

    for field in [
        "api",
        "version",
        "imagePullPolicy",
        "imagePullSecrets",
        "distributionChannel",
        "deploymentStrategy",
        "features",
        "storageClassName",
        "astarteInstanceID",
        "manualMaintenanceMode",
    ] {
        copy_if_exists(old_spec, &mut new_spec, &[field], &[field]);
    }

    if get_nested(old_spec, &["rbac"]).is_some() {
        warn!("spec.rbac is removed in v2alpha1; RBAC is always managed by the operator");
    }

    let cassandra = convert_cassandra_spec(old_spec, non_interactive);
    if !cassandra.is_empty() {
        new_spec.insert("cassandra".to_string(), Value::Object(cassandra));
    }

    let rabbitmq = convert_rabbitmq_spec(old_spec, non_interactive);
    if !rabbitmq.is_empty() {
        new_spec.insert("rabbitmq".to_string(), Value::Object(rabbitmq));
    }

    let vernemq = convert_vernemq_spec(old_spec);
    if !vernemq.is_empty() {
        new_spec.insert("vernemq".to_string(), Value::Object(vernemq));
    }

    let cfssl = convert_cfssl_spec(old_spec);
    if !cfssl.is_empty() {
        new_spec.insert("cfssl".to_string(), Value::Object(cfssl));
    }

    let components = convert_components_spec(old_spec);
    if !components.is_empty() {
        new_spec.insert("components".to_string(), Value::Object(components));
    }

    new_spec
}

fn convert_cassandra_spec(
    old_spec: &Map<String, Value>,
    non_interactive: bool,
) -> Map<String, Value> {
    let Some(old_cass) = old_spec.get("cassandra").and_then(Value::as_object) else {
        error!("spec.cassandra not found in v1alpha3 CR");
        return Map::new();
    };

    let mut new_cass = Map::new();

    for removed in [
        "deploy",
        "replicas",
        "image",
        "version",
        "storage",
        "maxHeapSize",
        "heapNewSize",
        "resources",
    ] {
        if old_cass.get(removed).is_some_and(|v| !v.is_null()) {
            info!("spec.cassandra.{removed} is removed in v2alpha1 and will be ignored");
        }
    }

    if let Some(keyspace) = get_nested(old_spec, &["astarteSystemKeyspace"]) {
        info!(
            "preserving custom spec.astarteSystemKeyspace under spec.cassandra.astarteSystemKeyspace"
        );
        new_cass.insert("astarteSystemKeyspace".to_string(), keyspace.clone());
    } else {
        let mut ks = Map::new();
        ks.insert("replicationFactor".to_string(), Value::Number(1.into()));
        ks.insert(
            "replicationStrategy".to_string(),
            Value::String("SimpleStrategy".to_string()),
        );
        new_cass.insert("astarteSystemKeyspace".to_string(), Value::Object(ks));
    }

    if old_cass
        .get("deploy")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        error!(
            "spec.cassandra.deploy=true is no longer supported in v2alpha1; external Cassandra connection is required"
        );
        let (secret_name, user_key, pass_key, host, port) = if non_interactive {
            (
                "astarte-scyllacloud-connection".to_string(),
                "username".to_string(),
                "password".to_string(),
                "cassandraconnectionhost.example.com".to_string(),
                9042i64,
            )
        } else {
            (
                prompt_line("new cassandra.connection.credentialsSecret.name: "),
                prompt_line("new cassandra.connection.credentialsSecret.usernameKey: "),
                prompt_line("new cassandra.connection.credentialsSecret.passwordKey: "),
                prompt_line("new cassandra.connection.nodes[0].host: "),
                prompt_i64("new cassandra.connection.nodes[0].port: ", 9042),
            )
        };
        let mut conn = Map::new();
        set_nested(
            &mut conn,
            &["credentialsSecret", "name"],
            Value::String(secret_name),
        );
        set_nested(
            &mut conn,
            &["credentialsSecret", "usernameKey"],
            Value::String(user_key),
        );
        set_nested(
            &mut conn,
            &["credentialsSecret", "passwordKey"],
            Value::String(pass_key),
        );
        let mut node = Map::new();
        node.insert("host".to_string(), Value::String(host));
        node.insert("port".to_string(), Value::Number(port.into()));
        conn.insert("nodes".to_string(), Value::Array(vec![Value::Object(node)]));
        new_cass.insert("connection".to_string(), Value::Object(conn));
        return new_cass;
    }

    let conn = convert_cassandra_connection_spec(old_cass);
    if !conn.is_empty() {
        new_cass.insert("connection".to_string(), Value::Object(conn));
    }
    new_cass
}

fn convert_cassandra_connection_spec(old_cass: &Map<String, Value>) -> Map<String, Value> {
    let mut new_conn = Map::new();
    let old_conn = old_cass.get("connection").and_then(Value::as_object);

    if let Some(conn) = old_conn {
        copy_if_exists(conn, &mut new_conn, &["poolSize"], &["poolSize"]);
        if let Some(ssl) = conn.get("sslConfiguration").and_then(Value::as_object) {
            let mut new_ssl = ssl.clone();
            if let Some(enabled) = new_ssl.remove("enabled") {
                new_ssl.insert("enable".to_string(), enabled);
            }
            new_conn.insert("sslConfiguration".to_string(), Value::Object(new_ssl));
        }
        warn!(
            "spec.cassandra.connection.{{username,password,autodiscovery}} are unsupported in v2alpha1 and ignored"
        );
        copy_if_exists(conn, &mut new_conn, &["secret"], &["credentialsSecret"]);
    }

    let parsed_nodes = parse_cassandra_str_nodes(old_cass);
    if !parsed_nodes.is_empty() {
        new_conn.insert("nodes".to_string(), Value::Array(parsed_nodes));
    }
    new_conn
}

fn convert_rabbitmq_spec(
    old_spec: &Map<String, Value>,
    non_interactive: bool,
) -> Map<String, Value> {
    let Some(old_rmq) = old_spec.get("rabbitmq").and_then(Value::as_object) else {
        error!("spec.rabbitmq not found in v1alpha3 CR");
        return Map::new();
    };

    let mut new_rmq = Map::new();
    copy_if_exists(
        old_rmq,
        &mut new_rmq,
        &["dataQueuesPrefix"],
        &["dataQueuesPrefix"],
    );
    copy_if_exists(
        old_rmq,
        &mut new_rmq,
        &["eventsExchangeName"],
        &["eventsExchangeName"],
    );

    for removed in [
        "deploy",
        "replicas",
        "image",
        "version",
        "storage",
        "resources",
        "additionalPlugins",
        "antiAffinity",
        "customAffinity",
    ] {
        if old_rmq.get(removed).is_some_and(|v| !v.is_null()) {
            info!("spec.rabbitmq.{removed} is removed in v2alpha1 and will be ignored");
        }
    }

    if old_rmq
        .get("deploy")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        error!(
            "spec.rabbitmq.deploy=true is no longer supported in v2alpha1; external RabbitMQ connection is required"
        );
        let (secret_name, user_key, pass_key) = if non_interactive {
            (
                "astarte-cloudamqp-connection".to_string(),
                "username".to_string(),
                "password".to_string(),
            )
        } else {
            (
                prompt_line("new rabbitmq.connection.credentialsSecret.name: "),
                prompt_line("new rabbitmq.connection.credentialsSecret.usernameKey: "),
                prompt_line("new rabbitmq.connection.credentialsSecret.passwordKey: "),
            )
        };
        let mut conn = Map::new();
        set_nested(
            &mut conn,
            &["credentialsSecret", "name"],
            Value::String(secret_name),
        );
        set_nested(
            &mut conn,
            &["credentialsSecret", "usernameKey"],
            Value::String(user_key),
        );
        set_nested(
            &mut conn,
            &["credentialsSecret", "passwordKey"],
            Value::String(pass_key),
        );
        new_rmq.insert("connection".to_string(), Value::Object(conn));
        return new_rmq;
    }

    let (conn, mgmt) = convert_rabbitmq_connection_spec(old_rmq, non_interactive);
    if !conn.is_empty() {
        new_rmq.insert("connection".to_string(), Value::Object(conn));
    }
    if !mgmt.is_empty() {
        new_rmq.insert("managementConnection".to_string(), Value::Object(mgmt));
    }
    new_rmq
}

fn convert_rabbitmq_connection_spec(
    old_rmq: &Map<String, Value>,
    non_interactive: bool,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut new_conn = Map::new();
    let old_conn = old_rmq.get("connection").and_then(Value::as_object);

    if let Some(conn) = old_conn {
        copy_if_exists(conn, &mut new_conn, &["host"], &["host"]);
        copy_if_exists(conn, &mut new_conn, &["port"], &["port"]);
        copy_if_exists(conn, &mut new_conn, &["virtualHost"], &["virtualHost"]);
        if let Some(ssl) = conn.get("sslConfiguration").and_then(Value::as_object) {
            let mut new_ssl = ssl.clone();
            if let Some(enabled) = new_ssl.remove("enabled") {
                new_ssl.insert("enable".to_string(), enabled);
            }
            new_conn.insert("sslConfiguration".to_string(), Value::Object(new_ssl));
        }
        warn!(
            "spec.rabbitmq.connection.{{username,password}} are unsupported in v2alpha1 and ignored"
        );
        copy_if_exists(conn, &mut new_conn, &["secret"], &["credentialsSecret"]);
    }

    let port_missing = new_conn
        .get("port")
        .and_then(Value::as_i64)
        .is_none_or(|p| p == 0);
    if port_missing {
        let port = if non_interactive {
            5672
        } else {
            warn!("rabbitmq.connection.port not set, please provide it:");
            prompt_i64("rabbitmq.connection.port: ", 5672)
        };
        new_conn.insert("port".to_string(), Value::Number(port.into()));
    }

    let host_missing = new_conn
        .get("host")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty);
    if host_missing {
        let host = if non_interactive {
            "rabbitmqconnectionhost.example.com".to_string()
        } else {
            warn!("rabbitmq.connection.host not set, please provide it:");
            prompt_line("rabbitmq.connection.host: ")
        };
        new_conn.insert("host".to_string(), Value::String(host));
    }

    let mut mgmt = Map::new();
    if non_interactive {
        let default_host = new_conn
            .get("host")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("rabbitmqconnectionhost.example.com")
            .to_string();
        mgmt.insert("host".to_string(), Value::String(default_host));
        mgmt.insert("port".to_string(), Value::Number(80.into()));
        if let Some(cs) = new_conn.get("credentialsSecret") {
            mgmt.insert("credentialsSecret".to_string(), cs.clone());
        }
    } else {
        let host = prompt_line("new rabbitmq.managementConnection.host: ");
        if !host.is_empty() {
            mgmt.insert("host".to_string(), Value::String(host));
        }
        let port = prompt_i64("new rabbitmq.managementConnection.port: ", 80);
        mgmt.insert("port".to_string(), Value::Number(port.into()));
        set_nested(
            &mut mgmt,
            &["credentialsSecret", "name"],
            Value::String(prompt_line(
                "new rabbitmq.managementConnection.credentialsSecret.name: ",
            )),
        );
        set_nested(
            &mut mgmt,
            &["credentialsSecret", "usernameKey"],
            Value::String(prompt_line(
                "new rabbitmq.managementConnection.credentialsSecret.usernameKey: ",
            )),
        );
        set_nested(
            &mut mgmt,
            &["credentialsSecret", "passwordKey"],
            Value::String(prompt_line(
                "new rabbitmq.managementConnection.credentialsSecret.passwordKey: ",
            )),
        );
    }

    (new_conn, mgmt)
}

fn convert_vernemq_spec(old_spec: &Map<String, Value>) -> Map<String, Value> {
    let Some(old_vmq) = old_spec.get("vernemq").and_then(Value::as_object) else {
        error!("spec.vernemq not found in v1alpha3 CR");
        return Map::new();
    };

    let mut new_vmq = Map::new();
    for field in CLUSTERED_RESOURCE_FIELDS {
        copy_if_exists(old_vmq, &mut new_vmq, &[field], &[field]);
    }
    for field in [
        "host",
        "port",
        "storage",
        "caSecret",
        "deviceHeartbeatSeconds",
        "maxOfflineMessages",
        "persistentClientExpiration",
        "mirrorQueue",
        "sslListener",
        "sslListenerCertSecretName",
    ] {
        copy_if_exists(old_vmq, &mut new_vmq, &[field], &[field]);
    }

    if new_vmq
        .get("port")
        .and_then(Value::as_i64)
        .is_none_or(|p| p == 0)
    {
        warn!("spec.vernemq.port not set, defaulting to 1883");
        new_vmq.insert("port".to_string(), Value::Number(1883.into()));
    }
    new_vmq
}

fn convert_cfssl_spec(old_spec: &Map<String, Value>) -> Map<String, Value> {
    let Some(old_cfssl) = old_spec.get("cfssl").and_then(Value::as_object) else {
        warn!("spec.cfssl not found in v1alpha3 CR");
        return Map::new();
    };

    let mut new_cfssl = Map::new();
    for field in [
        "deploy",
        "url",
        "caExpiry",
        "caSecret",
        "certificateExpiry",
        "dbConfig",
        "resources",
        "version",
        "image",
        "storage",
        "podLabels",
        "priorityClass",
    ] {
        copy_if_exists(old_cfssl, &mut new_cfssl, &[field], &[field]);
    }

    if let Some(old_csr) = old_cfssl.get("csrRootCa").and_then(Value::as_object) {
        let mut new_csr = Map::new();
        for field in ["CN", "key", "names"] {
            copy_if_exists(old_csr, &mut new_csr, &[field], &[field]);
        }
        copy_if_exists(old_csr, &mut new_csr, &["ca", "expiry"], &["expiry"]);
        if !new_csr.is_empty() {
            new_cfssl.insert("csrRootCa".to_string(), Value::Object(new_csr));
        }
    }

    if let Some(old_ca_cfg) = old_cfssl.get("caRootConfig").and_then(Value::as_object) {
        let mut new_ca_cfg = Map::new();
        copy_if_exists(
            old_ca_cfg,
            &mut new_ca_cfg,
            &["signing", "default"],
            &["signingDefault"],
        );
        if !new_ca_cfg.is_empty() {
            new_cfssl.insert("caRootConfig".to_string(), Value::Object(new_ca_cfg));
        }
    }

    new_cfssl
}

fn convert_components_spec(old_spec: &Map<String, Value>) -> Map<String, Value> {
    let Some(old_comps) = old_spec.get("components").and_then(Value::as_object) else {
        warn!("spec.components not found in v1alpha3 CR");
        return Map::new();
    };

    let mut new_comps = Map::new();

    if let Some(dup) = old_comps.get("dataUpdaterPlant").and_then(Value::as_object) {
        let mut out = Map::new();
        for f in CLUSTERED_RESOURCE_FIELDS {
            copy_if_exists(dup, &mut out, &[f], &[f]);
        }
        for f in ["prefetchCount", "dataQueueCount"] {
            copy_if_exists(dup, &mut out, &[f], &[f]);
        }
        if !out.is_empty() {
            new_comps.insert("dataUpdaterPlant".to_string(), Value::Object(out));
        }
    }

    if let Some(te) = old_comps.get("triggerEngine").and_then(Value::as_object) {
        let mut out = Map::new();
        for f in CLUSTERED_RESOURCE_FIELDS {
            copy_if_exists(te, &mut out, &[f], &[f]);
        }
        for f in ["eventsQueueName", "eventsRoutingKey"] {
            copy_if_exists(te, &mut out, &[f], &[f]);
        }
        if !out.is_empty() {
            new_comps.insert("triggerEngine".to_string(), Value::Object(out));
        }
    }

    if let Some(ae) = old_comps.get("appengineApi").and_then(Value::as_object) {
        let mut out = Map::new();
        for f in API_SPEC_FIELDS {
            copy_if_exists(ae, &mut out, &[f], &[f]);
        }
        for f in [
            "maxResultsLimit",
            "roomEventsQueueName",
            "roomEventsExchangeName",
        ] {
            copy_if_exists(ae, &mut out, &[f], &[f]);
        }
        if !out.is_empty() {
            new_comps.insert("appengineApi".to_string(), Value::Object(out));
        }
    }

    if let Some(dash) = old_comps.get("dashboard").and_then(Value::as_object) {
        let mut out = Map::new();
        for f in API_SPEC_FIELDS {
            copy_if_exists(dash, &mut out, &[f], &[f]);
        }
        for f in [
            "realmManagementApiUrl",
            "appEngineApiUrl",
            "pairingApiUrl",
            "flowApiUrl",
            "defaultRealm",
            "defaultAuth",
            "auth",
        ] {
            copy_if_exists(dash, &mut out, &[f], &[f]);
        }
        if !out.is_empty() {
            new_comps.insert("dashboard".to_string(), Value::Object(out));
        }
    }

    if let Some(flow) = old_comps.get("flow").and_then(Value::as_object) {
        let mut out = Map::new();
        for f in API_SPEC_FIELDS {
            copy_if_exists(flow, &mut out, &[f], &[f]);
        }
        if !out.is_empty() {
            new_comps.insert("flow".to_string(), Value::Object(out));
        }
    }

    for comp_name in ["pairing", "housekeeping", "realmManagement"] {
        if let Some(comp) = old_comps.get(comp_name).and_then(Value::as_object) {
            let merged = convert_generic_component_spec(comp);
            if !merged.is_empty() {
                new_comps.insert(comp_name.to_string(), Value::Object(merged));
            }
        }
    }

    new_comps
}

fn convert_generic_component_spec(comp: &Map<String, Value>) -> Map<String, Value> {
    let api = comp.get("api").and_then(Value::as_object);
    let backend = comp.get("backend").and_then(Value::as_object);

    match (api, backend) {
        (None, None) => Map::new(),
        (Some(a), None) => a.clone(),
        (None, Some(b)) => b.clone(),
        (Some(a), Some(b)) => {
            let mut out = Map::new();

            match (
                a.get("resources").and_then(Value::as_object),
                b.get("resources").and_then(Value::as_object),
            ) {
                (Some(ra), Some(rb)) => {
                    let summed = sum_resource_requirements(ra, rb);
                    if !summed.is_empty() {
                        out.insert("resources".to_string(), Value::Object(summed));
                    }
                }
                (Some(r), None) | (None, Some(r)) => {
                    out.insert("resources".to_string(), Value::Object(r.clone()));
                }
                (None, None) => {}
            }

            match (
                a.get("additionalEnv").and_then(Value::as_array),
                b.get("additionalEnv").and_then(Value::as_array),
            ) {
                (Some(ea), Some(eb)) => {
                    let merged = merge_additional_env(ea, eb);
                    if !merged.is_empty() {
                        out.insert("additionalEnv".to_string(), Value::Array(merged));
                    }
                }
                (Some(e), None) | (None, Some(e)) => {
                    out.insert("additionalEnv".to_string(), Value::Array(e.clone()));
                }
                (None, None) => {}
            }

            for f in API_SPEC_FIELDS {
                if *f == "resources" || *f == "additionalEnv" {
                    continue;
                }
                if let Some(val) = b.get(*f).filter(|v| !v.is_null()) {
                    out.insert((*f).to_string(), val.clone());
                } else if let Some(val) = a.get(*f).filter(|v| !v.is_null()) {
                    out.insert((*f).to_string(), val.clone());
                }
            }

            out
        }
    }
}

fn prompt_line(label: &str) -> String {
    print!("{label}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    line.trim().to_string()
}

fn prompt_i64(label: &str, default_val: i64) -> i64 {
    let resp = prompt_line(label);
    resp.parse::<i64>().unwrap_or(default_val)
}
