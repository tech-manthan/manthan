# manthan-settings

The settings hierarchy of the agent (ARCHITECTURE-PLAN §7.1 "Settings", §11.5): which
`settings.json` files exist, how they are read, and how they merge, with the source of every
value so `/permissions`, `/config` and `/status` can say where a rule or setting came from.

Order, highest first: **managed policy** (a file an administrator installs, plus the org policy
from Manthan Server) > **command line** > **local** (`<project>/.manthan/settings.local.json`) >
**project** (`<project>/.manthan/settings.json`) > **user** (`~/.manthan/settings.json`).
Scalars: the highest layer that sets one wins. Lists (permission rules, hooks, directories):
merged from every layer, each entry keeping its source. A managed file can lock parts so lower
layers cannot add to them.

Types only plus a plain merge; no I/O beyond reading the files it is given. The permission
engine, hooks, the sandbox and plugins read their sections from [`EffectiveSettings`].

Contract: `docs/specs/agent-settings.md`. Decision record: ADR-0024. Depends only on
`manthan-agent-protocol`.
