//! `models` and `model_aliases`, which share one namespace (R2-8).

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{Arg, FromRow, Result, Row, SqlRepos, Tx, args, in_tx, json, text};
use crate::repo::{ModelRepo, RepoError};
use crate::rows::{AliasRow, ModelPatch, ModelRow, ModelSource, NewModel};

impl FromRow for ModelRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            name: r.get("name")?,
            display_name: r.get("display_name")?,
            source: r.parse("source")?,
            backend: r.parse("backend")?,
            capabilities: r.json("capabilities")?,
            path: r.get("path")?,
            sha256: r.get("sha256")?,
            mmproj_path: r.get("mmproj_path")?,
            mmproj_sha256: r.get("mmproj_sha256")?,
            url: r.get("url")?,
            settings: r.json("settings")?,
            ctx_size: r.get("ctx_size")?,
            max_context: r.get("max_context")?,
            max_output_tokens: r.get("max_output_tokens")?,
            load_mode: r.parse("load_mode")?,
            idle_unload_ms: r.get("idle_unload_ms")?,
            memory_estimate_mb: r.get("memory_estimate_mb")?,
            allowed_plans: r.json("allowed_plans")?,
            enabled: r.get("enabled")?,
            owned_by: r.get("owned_by")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

impl FromRow for AliasRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            alias: r.get("alias")?,
            model_id: r.get("model_id")?,
            source: r.parse("source")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

macro_rules! insert_model {
    ($end:literal) => {
        concat!(
            "INSERT INTO models (id, name, display_name, source, backend, capabilities, path, sha256,
                mmproj_path, mmproj_sha256, url, settings, ctx_size, max_context, max_output_tokens,
                load_mode, idle_unload_ms, memory_estimate_mb, allowed_plans, enabled, owned_by,
                created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18,
                $19, $20, $21, $22, $22) ",
            $end
        )
    };
}

const INSERT: &str = insert_model!("RETURNING *");

/// A partial index is only a conflict target if its predicate is repeated. `$23` = now.
const UPSERT: &str = insert_model!(
    "ON CONFLICT (name) WHERE deleted_at IS NULL DO UPDATE SET
        display_name = excluded.display_name, source = excluded.source, backend = excluded.backend,
        capabilities = excluded.capabilities, path = excluded.path, sha256 = excluded.sha256,
        mmproj_path = excluded.mmproj_path, mmproj_sha256 = excluded.mmproj_sha256,
        url = excluded.url, settings = excluded.settings, ctx_size = excluded.ctx_size,
        max_context = excluded.max_context, max_output_tokens = excluded.max_output_tokens,
        load_mode = excluded.load_mode, idle_unload_ms = excluded.idle_unload_ms,
        memory_estimate_mb = excluded.memory_estimate_mb, allowed_plans = excluded.allowed_plans,
        enabled = excluded.enabled, owned_by = excluded.owned_by, updated_at = $23"
);

const LIVE_BY_NAME: &str = "SELECT * FROM models WHERE name = $1 AND deleted_at IS NULL";

fn insert_args(new: NewModel) -> Result<Vec<Arg>> {
    Ok(args![
        new.id,
        new.name,
        new.display_name,
        text(&new.source),
        text(&new.backend),
        json(&new.capabilities)?,
        new.path,
        new.sha256,
        new.mmproj_path,
        new.mmproj_sha256,
        new.url,
        json(&new.settings)?,
        new.ctx_size,
        new.max_context,
        new.max_output_tokens,
        text(&new.load_mode),
        new.idle_unload_ms,
        new.memory_estimate_mb,
        json(&new.allowed_plans)?,
        new.enabled,
        new.owned_by,
        new.created_at,
    ])
}

/// Every caller holds [`Tx::lock_model_names`].
impl Tx {
    async fn name_is_not_an_alias(&mut self, name: &str) -> Result<()> {
        let sql = "SELECT COUNT(*) AS n FROM model_aliases WHERE alias = $1";
        match self.number(sql, args![name]).await? {
            0 => Ok(()),
            _ => Err(RepoError::Conflict("alias")),
        }
    }

    async fn put_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        source: ModelSource,
        now: UnixMillis,
    ) -> Result<AliasRow> {
        if self
            .opt::<ModelRow>(LIVE_BY_NAME, args![alias])
            .await?
            .is_some()
        {
            return Err(RepoError::Conflict("name"));
        }
        self.one(
            "INSERT INTO model_aliases (id, alias, model_id, source, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $5)
            ON CONFLICT (alias) DO UPDATE SET model_id = excluded.model_id,
                source = excluded.source, updated_at = excluded.updated_at
            RETURNING *",
            args![Uuid::now_v7(), alias, model_id, text(&source), now],
        )
        .await
    }

    /// Takes a name back for the config. Returns the admin-made alias that had it.
    async fn remove_admin_alias(&mut self, name: &str) -> Result<Option<String>> {
        let sql = "DELETE FROM model_aliases WHERE alias = $1 AND source = 'admin' RETURNING *";
        let removed: Option<AliasRow> = self.opt(sql, args![name]).await?;
        Ok(removed.map(|a| a.alias))
    }

    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE models SET deleted_at = $2, updated_at = $2
            WHERE id = $1 AND deleted_at IS NULL";
        if self.execute(sql, args![id, now]).await? == 0 {
            return Err(RepoError::NotFound);
        }
        let aliases = "DELETE FROM model_aliases WHERE model_id = $1";
        self.execute(aliases, args![id]).await.map(drop)
    }
}

#[async_trait]
impl ModelRepo for SqlRepos {
    async fn list(&self, include_deleted: bool) -> Result<Vec<ModelRow>> {
        let sql = "SELECT * FROM models WHERE $1 OR deleted_at IS NULL ORDER BY id";
        self.all(sql, args![include_deleted]).await
    }

    async fn get(&self, id: Uuid) -> Result<ModelRow> {
        self.one("SELECT * FROM models WHERE id = $1", args![id])
            .await
    }

    async fn sync_config(
        &self,
        models: Vec<NewModel>,
        aliases: Vec<(String, String)>,
        now: UnixMillis,
    ) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_model_names().await?;
        let old = "SELECT * FROM models WHERE source = 'config' AND deleted_at IS NULL";
        for old in tx.all::<ModelRow>(old, args![]).await? {
            if models.iter().all(|m| m.name != old.name) {
                tx.delete_model(old.id, now).await?;
            }
        }
        let old = "SELECT * FROM model_aliases WHERE source = 'config'";
        for old in tx.all::<AliasRow>(old, args![]).await? {
            if aliases.iter().all(|(alias, _)| *alias != old.alias) {
                let sql = "DELETE FROM model_aliases WHERE id = $1";
                tx.execute(sql, args![old.id]).await?;
            }
        }
        let mut removed = Vec::new();
        for model in models {
            removed.extend(tx.remove_admin_alias(&model.name).await?);
            tx.name_is_not_an_alias(&model.name).await?;
            let mut args = insert_args(NewModel {
                source: ModelSource::Config,
                ..model
            })?;
            args.push(now.into());
            tx.execute(UPSERT, args).await?;
        }
        for (alias, model) in aliases {
            let model: ModelRow = tx.one(LIVE_BY_NAME, args![model]).await?;
            removed.extend(tx.remove_admin_alias(&alias).await?);
            match tx
                .put_alias(&alias, model.id, ModelSource::Config, now)
                .await
            {
                Err(RepoError::Conflict("name")) => return Err(RepoError::AliasIsModel(alias)),
                result => result?,
            };
        }
        tx.commit().await?;
        for alias in removed {
            tracing::warn!(
                alias,
                "removed an alias made in the admin UI: the config uses its name"
            );
        }
        Ok(())
    }

    async fn create(&self, new: NewModel) -> Result<ModelRow> {
        in_tx!(self, tx => tx.create_model(new))
    }

    async fn update(&self, id: Uuid, patch: ModelPatch, now: UnixMillis) -> Result<ModelRow> {
        in_tx!(self, tx => tx.update_model(id, patch, now))
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        in_tx!(self, tx => tx.soft_delete_model(id, now))
    }

    async fn list_aliases(&self) -> Result<Vec<AliasRow>> {
        let sql = "SELECT a.* FROM model_aliases a JOIN models m ON m.id = a.model_id
            WHERE m.deleted_at IS NULL ORDER BY a.id";
        self.all(sql, args![]).await
    }

    async fn set_alias(&self, alias: &str, model_id: Uuid, now: UnixMillis) -> Result<AliasRow> {
        in_tx!(self, tx => tx.set_alias(alias, model_id, now))
    }

    async fn delete_alias(&self, alias: &str) -> Result<()> {
        in_tx!(self, tx => tx.delete_alias(alias))
    }
}

/// Admin model writes, for the repository and for units of work.
impl Tx {
    pub(super) async fn create_model(&mut self, new: NewModel) -> Result<ModelRow> {
        self.lock_model_names().await?;
        self.name_is_not_an_alias(&new.name).await?;
        self.one(INSERT, insert_args(new)?).await
    }

    pub(super) async fn update_model(
        &mut self,
        id: Uuid,
        patch: ModelPatch,
        now: UnixMillis,
    ) -> Result<ModelRow> {
        self.one(
            "UPDATE models SET display_name = COALESCE($2, display_name),
                capabilities = COALESCE($3, capabilities),
                path = CASE WHEN $4 THEN $5 ELSE path END,
                sha256 = CASE WHEN $6 THEN $7 ELSE sha256 END,
                mmproj_path = CASE WHEN $8 THEN $9 ELSE mmproj_path END,
                mmproj_sha256 = CASE WHEN $10 THEN $11 ELSE mmproj_sha256 END,
                settings = COALESCE($12, settings), ctx_size = COALESCE($13, ctx_size),
                max_output_tokens = COALESCE($14, max_output_tokens),
                memory_estimate_mb = COALESCE($15, memory_estimate_mb),
                owned_by = COALESCE($16, owned_by), updated_at = $17
            WHERE id = $1 AND deleted_at IS NULL RETURNING *",
            args![
                id,
                patch.display_name,
                patch.capabilities.as_ref().map(json).transpose()?,
                patch.path.is_some(),
                patch.path.flatten(),
                patch.sha256.is_some(),
                patch.sha256.flatten(),
                patch.mmproj_path.is_some(),
                patch.mmproj_path.flatten(),
                patch.mmproj_sha256.is_some(),
                patch.mmproj_sha256.flatten(),
                patch.settings.as_ref().map(json).transpose()?,
                patch.ctx_size,
                patch.max_output_tokens,
                patch.memory_estimate_mb,
                patch.owned_by,
                now,
            ],
        )
        .await
    }

    pub(super) async fn soft_delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.lock_model_names().await?;
        self.delete_model(id, now).await
    }

    pub(super) async fn set_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<AliasRow> {
        self.lock_model_names().await?;
        let live = "SELECT * FROM models WHERE id = $1 AND deleted_at IS NULL";
        self.one::<ModelRow>(live, args![model_id]).await?;
        self.put_alias(alias, model_id, ModelSource::Admin, now)
            .await
    }

    pub(super) async fn delete_alias(&mut self, alias: &str) -> Result<()> {
        match self
            .execute("DELETE FROM model_aliases WHERE alias = $1", args![alias])
            .await?
        {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }
}
