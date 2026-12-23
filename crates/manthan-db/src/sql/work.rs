//! Units of work (request 83): the admin writes of the repositories and the audit insert on one
//! [`Tx`], so a change and its audit row are stored together or not at all.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{Result, SqlRepos, Tx};
use crate::repo::{AtomicRepo, RepoError, UnitOfWork};
use crate::rows::{
    AliasRow, FlagRulePatch, FlagRuleRow, ModelPatch, ModelRow, NewAuditRow, NewFlagRule, NewModel,
    NewPlan, PlanPatch, PlanRow,
};

/// One open transaction. Dropped without `commit`, sqlx rolls it back.
struct SqlWork(Tx);

#[async_trait]
impl AtomicRepo for SqlRepos {
    async fn begin(&self) -> std::result::Result<Box<dyn UnitOfWork>, RepoError> {
        Ok(Box::new(SqlWork(SqlRepos::begin(self).await?)))
    }
}

#[async_trait]
impl UnitOfWork for SqlWork {
    async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow> {
        self.0.create_plan(new).await
    }

    async fn update_plan(
        &mut self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow> {
        self.0.update_plan(id, patch, now).await
    }

    async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.0.delete_plan(id, now).await
    }

    async fn create_model(&mut self, new: NewModel) -> Result<ModelRow> {
        self.0.create_model(new).await
    }

    async fn update_model(
        &mut self,
        id: Uuid,
        patch: ModelPatch,
        now: UnixMillis,
    ) -> Result<ModelRow> {
        self.0.update_model(id, patch, now).await
    }

    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.0.soft_delete_model(id, now).await
    }

    async fn set_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<AliasRow> {
        self.0.set_alias(alias, model_id, now).await
    }

    async fn delete_alias(&mut self, alias: &str) -> Result<()> {
        self.0.delete_alias(alias).await
    }

    async fn set_override(
        &mut self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>> {
        self.0.set_override(key, value, note, by, now).await
    }

    async fn clear_override(&mut self, key: &str) -> Result<Option<Value>> {
        self.0.clear_override(key).await
    }

    async fn create_rule(&mut self, new: NewFlagRule) -> Result<FlagRuleRow> {
        self.0.create_rule(new).await
    }

    async fn update_rule(
        &mut self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow)> {
        self.0.update_rule(id, patch, now).await
    }

    async fn delete_rule(&mut self, id: Uuid) -> Result<FlagRuleRow> {
        self.0.delete_rule(id).await
    }

    async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.0.anonymise_user(id, now).await
    }

    async fn audit(&mut self, row: NewAuditRow) -> Result<()> {
        self.0.insert_audit(row).await
    }

    async fn commit(self: Box<Self>) -> Result<()> {
        self.0.commit().await
    }
}
