-- org_memberships: the directory's id of a person provisioned over SCIM (`externalId`), unique
-- inside one org, so an identity provider can find its users again by its own id
-- (docs/specs/db-schema.md § Server v1 tables). Same portability rules as 0001_init.sql.
ALTER TABLE org_memberships ADD COLUMN external_id TEXT;
CREATE UNIQUE INDEX org_memberships_external_uq ON org_memberships (org_id, external_id)
    WHERE external_id IS NOT NULL;

-- usage_events: per-org monthly totals (budgets, dashboards) read by org and time.
CREATE INDEX usage_events_org_team_idx ON usage_events (org_id, team_id, created_at);
