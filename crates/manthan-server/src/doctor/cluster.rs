//! The cluster checks: `cluster` (the settings several replicas need), `valkey` (it answers, and
//! the replicas announced there share this one's keys) and `bucket` (the S3 bucket takes a write).
//!
//! `bucket` is the one check that writes: it stores, reads back and deletes one small object
//! named `manthan-check-<random>` under `files.s3.prefix`.

use std::collections::{BTreeMap, BTreeSet};

use manthan_cluster::{Cluster, NodeInfo};
use manthan_config::{FileStoreKind, Loaded};

use super::{DoctorOptions, Report};

/// `cluster`: mode, and what cluster mode needs. Config validation already refuses a cluster
/// without Postgres, Valkey or a shared JWT key file; this reports the warnings that remain.
pub fn settings(report: &mut Report, loaded: &Loaded) {
    let config = &loaded.config;
    if !config.cluster.is_cluster() {
        report.ok("cluster", "single server (cluster.mode = \"single\")");
        return;
    }
    let mut problems = Vec::new();
    let url = config.database.url.expose();
    if !(url.starts_with("postgres:") || url.starts_with("postgresql:")) {
        problems.push("database.url is not Postgres");
    }
    if config.files.store == FileStoreKind::Local {
        report.warn(
            "cluster",
            "files.store = \"local\": each replica sees only the uploads it received",
            "use files.store = \"s3\", or one shared folder mounted at files.dir on every replica",
        );
    }
    if config.secrets.sealing_key.is_none() {
        report.warn(
            "cluster",
            "no secrets.sealing_key: sign-in secrets sealed on one replica cannot be opened on another",
            "set the same secrets.sealing_key_file on every replica",
        );
    }
    if problems.is_empty() {
        report.ok(
            "cluster",
            "cluster mode: Postgres, Valkey and a shared JWT key are set",
        );
    } else {
        report.fail(
            "cluster",
            problems.join("; "),
            "see the guide on running several servers",
        );
    }
}

/// `valkey`: one `PING`, then the announced replicas compared with each other and with this
/// configuration's sealing key.
pub async fn valkey(report: &mut Report, loaded: &Loaded, options: &DoctorOptions) {
    let config = &loaded.config;
    if !config.cluster.is_cluster() {
        report.skip("valkey", "single server");
        return;
    }
    if options.offline {
        report.skip("valkey", "--offline");
        return;
    }
    let mut cluster_config = config.cluster.clone();
    cluster_config.valkey_timeout = cluster_config.valkey_timeout.min(options.timeout);
    let cluster = match Cluster::connect(&cluster_config).await {
        Ok(c) => c,
        Err(error) => {
            report.fail(
                "valkey",
                format!("cannot reach Valkey: {error}"),
                "check cluster.valkey_url (or its file) and that valkey-server runs",
            );
            return;
        }
    };
    let nodes = cluster.nodes().await;
    cluster.stop();
    let nodes = match nodes {
        Ok(n) => n,
        Err(error) => {
            report.fail(
                "valkey",
                format!("replica list: {error}"),
                "check Valkey's ACL allows SCAN and GET",
            );
            return;
        }
    };
    let ours = config
        .secrets
        .sealing_key
        .as_ref()
        .and_then(|k| manthan_auth::sealer::ChaChaSealer::parse(k).ok())
        .map(|s| s.sealing_key_id().to_owned())
        .unwrap_or_default();
    report_nodes(report, &nodes, &ours);
}

/// The findings for a list of announced replicas.
pub fn report_nodes(report: &mut Report, nodes: &[NodeInfo], sealing_key_id: &str) {
    if nodes.is_empty() {
        report.ok("valkey", "Valkey answers; no replica is running now");
        return;
    }
    let names: Vec<&str> = nodes.iter().map(|n| n.node_id.as_str()).collect();
    report.ok(
        "valkey",
        format!(
            "Valkey answers; {} replica(s) running: {}",
            nodes.len(),
            names.join(", ")
        ),
    );
    let jwt: BTreeSet<&str> = nodes.iter().map(|n| n.jwt_kid.as_str()).collect();
    if jwt.len() > 1 {
        report.fail(
            "valkey",
            "the replicas sign with different JWT keys: a token from one is refused by another",
            "point auth.jwt.key_file at the same key on every replica",
        );
    }
    let sealing: BTreeSet<&str> = nodes.iter().map(|n| n.sealing_key_id.as_str()).collect();
    if sealing.len() > 1 || sealing.iter().any(|id| *id != sealing_key_id) {
        report.fail(
            "valkey",
            "the replicas (or this configuration) use different sealing keys",
            "set the same secrets.sealing_key_file on every replica",
        );
    }
    let versions: BTreeMap<&str, usize> = nodes.iter().fold(BTreeMap::new(), |mut m, n| {
        *m.entry(n.version.as_str()).or_default() += 1;
        m
    });
    if versions.len() > 1 {
        let list: Vec<String> = versions.iter().map(|(v, n)| format!("{v} ({n})")).collect();
        report.warn(
            "valkey",
            format!("the replicas run different versions: {}", list.join(", ")),
            "finish the rolling upgrade",
        );
    }
}

/// `bucket`: writes, reads back and deletes a probe object.
pub async fn bucket(
    report: &mut Report,
    loaded: &Loaded,
    env: &BTreeMap<String, String>,
    options: &DoctorOptions,
) {
    let config = &loaded.config;
    if config.files.store != FileStoreKind::S3 {
        report.skip("bucket", "files.store is not \"s3\"");
        return;
    }
    if options.offline {
        report.skip("bucket", "--offline");
        return;
    }
    let store = match crate::boot::file_store(config, env) {
        Ok(store) => store,
        Err(error) => {
            report.fail("bucket", error.to_string(), "fix [files.s3]");
            return;
        }
    };
    let check = tokio::time::timeout(options.timeout * 3, store.check()).await;
    match check {
        Ok(Ok(())) => report.ok(
            "bucket",
            format!("bucket {} takes writes, reads and deletes", config.files.s3.bucket),
        ),
        Ok(Err(error)) => report.fail(
            "bucket",
            format!("bucket {}: {error}", config.files.s3.bucket),
            "check files.s3.bucket, region, endpoint, path_style and that the key may put, get and delete objects",
        ),
        Err(_) => report.fail(
            "bucket",
            format!("bucket {}: timed out", config.files.s3.bucket),
            "check files.s3.endpoint and the network",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::Status;

    fn node(id: &str, jwt: &str, sealing: &str, version: &str) -> NodeInfo {
        NodeInfo {
            node_id: id.into(),
            version: version.into(),
            jwt_kid: jwt.into(),
            sealing_key_id: sealing.into(),
            started_at: 0,
            seen_at: 0,
            leads: vec![],
        }
    }

    #[test]
    fn replicas_with_other_keys_or_versions_are_reported() {
        let mut report = Report::default();
        report_nodes(
            &mut report,
            &[node("a", "k", "s", "1"), node("b", "k", "s", "1")],
            "s",
        );
        assert!(!report.failed());

        let mut report = Report::default();
        report_nodes(
            &mut report,
            &[node("a", "k", "s", "1"), node("b", "x", "s", "2")],
            "s",
        );
        let statuses: Vec<_> = report.findings.iter().map(|f| f.status).collect();
        assert_eq!(statuses, [Status::Ok, Status::Fail, Status::Warn]);

        let mut report = Report::default();
        report_nodes(&mut report, &[node("a", "k", "s", "1")], "other");
        assert!(report.failed(), "this configuration's sealing key differs");
    }
}
