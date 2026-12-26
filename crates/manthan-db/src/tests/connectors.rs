//! What every [`crate::ConnectorRepo`] must do, on the fake, SQLite and Postgres.

use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use super::suite::{T0, at, new_audit, user};
use crate::connectors::{ConnectorAuth, ConnectorRow};
use crate::rows::{Actor, AuditQuery, PageReq};
use crate::{RepoError, Repos};

fn connector(name: &str, by: Uuid) -> ConnectorRow {
    ConnectorRow {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        title: format!("{name} tools"),
        url: format!("https://{name}.example/mcp"),
        enabled: false,
        auth_kind: ConnectorAuth::Bearer,
        secret_sealed: Some("v1:k:sealed".to_owned()),
        settings: json!({"allowed_plans": ["team"]}),
        tools: json!([]),
        tools_checked_at: None,
        created_by: Some(by),
        created_at: T0,
        updated_at: T0,
    }
}

#[allow(clippy::too_many_lines)] // One story.
pub async fn connectors_keep_unique_names_and_their_audit_rows(r: Repos) {
    let admin = user(&r, "admin@x").await;
    let audit = || new_audit(Actor::User(admin), "connector.create", T0);
    let docs = r
        .connectors
        .create(connector("docs", admin), audit())
        .await
        .unwrap();
    assert_eq!(r.connectors.get(docs.id).await.unwrap(), docs);
    assert_eq!(
        r.connectors
            .create(connector("docs", admin), audit())
            .await
            .unwrap_err(),
        RepoError::Conflict("connector_name")
    );
    let wiki = r
        .connectors
        .create(connector("wiki", admin), audit())
        .await
        .unwrap();
    let names: Vec<String> = r
        .connectors
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["docs", "wiki"]);

    // Update keeps who made it and when; a taken name is refused.
    let mut changed = docs.clone();
    changed.enabled = true;
    changed.title = "Docs".to_owned();
    changed.auth_kind = ConnectorAuth::None;
    changed.secret_sealed = None;
    changed.created_by = None;
    changed.updated_at = at(5);
    let stored = r
        .connectors
        .update(
            changed,
            new_audit(Actor::User(admin), "connector.update", at(5)),
        )
        .await
        .unwrap();
    assert!(stored.enabled);
    assert_eq!(stored.created_by, Some(admin));
    assert_eq!(stored.created_at, T0);
    assert_eq!(stored.secret_sealed, None);
    let mut clash = wiki.clone();
    clash.name = "docs".to_owned();
    assert_eq!(
        r.connectors.update(clash, audit()).await.unwrap_err(),
        RepoError::Conflict("connector_name")
    );

    let tools = json!([{"name": "search", "description": "Find pages"}]);
    let stored = r
        .connectors
        .set_tools(docs.id, tools.clone(), at(9))
        .await
        .unwrap();
    assert_eq!(stored.tools, tools);
    assert_eq!(stored.tools_checked_at, Some(at(9)));

    r.connectors
        .delete(
            docs.id,
            new_audit(Actor::User(admin), "connector.delete", at(10)),
        )
        .await
        .unwrap();
    assert_eq!(
        r.connectors.get(docs.id).await.unwrap_err(),
        RepoError::NotFound
    );
    assert_eq!(
        r.connectors
            .delete(
                docs.id,
                new_audit(Actor::User(admin), "connector.delete", at(11))
            )
            .await
            .unwrap_err(),
        RepoError::NotFound
    );
    let q = AuditQuery {
        action_prefix: Some("connector.".to_owned()),
        ..AuditQuery::default()
    };
    let page = PageReq {
        limit: 50,
        after: None,
    };
    let actions: Vec<String> = r
        .audit
        .list(q, page)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|a| a.action)
        .collect();
    // Two creates, one update, one delete: refused writes leave no row.
    assert_eq!(actions.len(), 4, "{actions:?}");
}
