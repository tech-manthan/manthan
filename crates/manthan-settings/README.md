# manthan-settings

The settings hierarchy of the agent (ARCHITECTURE-PLAN §7.1 "Settings", §11.5): which
`settings.json` files exist, how they are read, and how they merge, with the source of every
value so `/permissions`, `/config` and `/status` can say where a rule or setting came from.

Order, highest first: **managed** (a file an administrator installs, per OS: `paths.rs`) >
**org** (the server's `agent.*` flags folded into its `GET /v1/agent/policy` body: `org.rs`) >
**command line** (`--settings`, `--allow/--ask/--deny`, `--mode`) > **local**
(`<project>/.manthan/settings.local.json`) > **project** (`<project>/.manthan/settings.json`) >
**user** (`~/.manthan/settings.json`) > **plugins** (hooks only). `load_layers(&LoadSpec)` reads
them; `Layers::merge_with(MergeOptions { project_trusted })` merges, keeping an untrusted
project's files to what only tightens and reporting everything not applied in
`EffectiveSettings::ignored`.
Scalars: the highest layer that sets one wins. Lists (permission rules, hooks, directories):
merged from every layer, each entry keeping its source. A managed file can lock parts so lower
layers cannot add to them.

Types plus the merge; no I/O beyond reading the files it is given and the owner-only atomic
`write_settings_file` / `update_settings_file`. Property tests of the merge: `tests/merge_props.rs`. The permission
engine, hooks, the sandbox and plugins read their sections from [`EffectiveSettings`].

Contract: `docs/specs/agent-settings.md`. Decision record: ADR-0024. Depends only on
`manthan-agent-protocol`.
