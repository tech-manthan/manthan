# ADR-0020: Organisations as an optional tenant layer over personal accounts, isolated in the repositories

- **Status:** Proposed (contract step; accepted when the coordinator merges it and the user approves)
- **Date:** 2026-12-25
- **Deciders:** project owner (Phase 3 plan), contract step
- **Contract:** [server-v1.md](../specs/server-v1.md) § Organisations and tenancy

## Context

Phase 1 has one kind of tenant: the user. Phase 3 adds teams and companies: organisations with
members, roles, teams, SSO, SCIM, budgets and usage per team, while personal use (the free plan)
must keep working with no organisation at all. The server runs on one SQLite file on a laptop and
on Postgres in a cluster, with the same SQL. Mistakes here leak one company's chats to another, so
isolation must be hard to get wrong.

## Decision

- **One account per person, any number of organisations.** `users` stays the identity; an
  organisation is a row in `organizations`, and membership is `org_memberships (org_id, user_id,
  role, source)`. Nothing requires an org: rows with `org_id` NULL are personal.
- **Fixed roles** `owner`, `admin`, `member`, `viewer`, ranked, with one permission table in code
  (`manthan_auth::org_authz`). No custom roles yet; API key scopes stay as they are and keys can be
  bound to one org (`api_keys.org_id`).
- **Teams are inside one org.** `team_memberships` references both `(team_id, org_id)` of `teams`
  and `(org_id, user_id)` of `org_memberships`, so a team member is always an org member, and
  leaving the org removes the team memberships in the database itself (composite foreign keys,
  ON DELETE CASCADE). This works the same on SQLite and Postgres.
- **Resources carry the acting org.** Conversations, projects, files, stored responses, usage
  events and keys have a nullable `org_id`. The owner stays the person (`user_id`); the org says
  whose plan, budget and dashboards the work counts against, and who may see a share.
- **Isolation lives in the repository signatures.** Every read takes the owner `user_id` or the
  `org_id` and returns `NotFound` for anything else, so a handler cannot forget the check; the
  gateway turns that into 404, never 403. The fakes behave the same and the isolation tests run
  against them and against SQL.
- **No row-level security, no schema per tenant, no database per tenant.** One schema, plain
  WHERE clauses.
- **Quotas.** An org may have its own plan; requests in the org use it. Monthly tokens and org
  budgets are counters in `RateLimitStore` keyed by period, so one server keeps them in memory and
  a cluster in Valkey.

## Consequences

- Personal accounts are unchanged; organisations can be switched off entirely (`orgs.enabled`).
- Every new repository method needs an owner or org argument; reviews check it.
- Chats, projects and files made in an org belong to the org (decided by the user on
  2026-12-25). When a person leaves or is removed, everything they made in the org stays there,
  and they lose all access to it at once: they cannot open, continue, share, export or delete
  any of it, and their API keys scoped to the org stop working. Org owners and admins can keep,
  read and export those chats, and every such read is written to the audit log. Purging a
  deleted org removes everything that acted in it (cascading foreign keys); usage history stays
  with the org cleared.
- Without row-level security, a raw SQL query in a handler could bypass isolation. Handlers never
  run SQL; only `manthan-db` does.

## Alternatives considered

- **Org-only model (every user in a personal org):** simpler joins, but every Phase 1 table and
  query would change, and the free personal plan would carry org concepts. Rejected.
- **Postgres row-level security:** strong, but not available on SQLite, and the SQL must stay
  portable (ADR-0005). Rejected.
- **Schema or database per tenant:** strong isolation, but heavy migrations and no shared
  dashboards for the server admin. Rejected for now; possible for a hosted enterprise offering.
- **Custom roles and fine-grained permissions now:** not needed for the checklist; the fixed table
  can grow into it.
