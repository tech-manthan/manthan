# Manthan documentation map

Where each kind of document lives, and which ones are binding.

| What | Where | Binding? |
|---|---|---|
| Agent / contributor instructions | [`CLAUDE.md`](../CLAUDE.md), `AGENTS.md`, `CONTRIBUTING.md` (repo root) | Yes, for how work is done |
| Full design | [`ARCHITECTURE-PLAN.md`](../ARCHITECTURE-PLAN.md) + [`diagrams/`](../diagrams/) | Direction; ADRs and specs win where more specific |
| Build plan | [`docs/phases/`](phases/README.md) | Yes: phase order, workstreams, working rules |
| Decisions | [`docs/adr/`](adr/README.md) | Yes |
| Contracts | [`docs/specs/`](specs/) | Yes: changing one needs an ADR update + the user's approval |

`AGENTS.md` and `CONTRIBUTING.md` are written in Phase 0.G; until they land, `CLAUDE.md` and
`docs/phases/README.md` hold the rules.

## Start here

1. [`CLAUDE.md`](../CLAUDE.md): what Manthan is, fixed decisions, commands, rules.
2. [`docs/phases/README.md`](phases/README.md): phases and the multi-agent working rules.
3. The phase you work on, then the specs and ADRs it references.

## Architecture plan and diagrams

- [`ARCHITECTURE-PLAN.md`](../ARCHITECTURE-PLAN.md): server (Part 1), agent/editor/extensions/CLI
  (Part 2), multi-model serving (§8), Mac hosting (§9), context/memory/multimodal (§10),
  permissions (§11), decisions and feature flags (§12).
- [`diagrams/`](../diagrams/): rendered PNGs referenced from the plan (`01-system-overview.png` …
  `15-feature-flags.png`). The Mermaid source sits under each image in the plan.

## Phases

| Phase | Document |
|---|---|
| Overview + working rules | [`phases/README.md`](phases/README.md) |
| 0 Foundation | [`PHASE-0-foundation.md`](phases/PHASE-0-foundation.md) |
| 1 Server MVP | [`PHASE-1-server-mvp.md`](phases/PHASE-1-server-mvp.md) |
| 2 Agent + CLI MVP | [`PHASE-2-agent-cli-mvp.md`](phases/PHASE-2-agent-cli-mvp.md) |
| 3 Server v1 | [`PHASE-3-server-v1.md`](phases/PHASE-3-server-v1.md) |
| 4 Agent v1 | [`PHASE-4-agent-v1.md`](phases/PHASE-4-agent-v1.md) |
| 5 Extensions + ACP | [`PHASE-5-extensions-acp.md`](phases/PHASE-5-extensions-acp.md) |
| 6 Manthan Editor | [`PHASE-6-editor.md`](phases/PHASE-6-editor.md) |
| 7 Platform + scale | [`PHASE-7-platform-scale.md`](phases/PHASE-7-platform-scale.md) |

- [`phases/requests.md`](phases/requests.md): cross-workstream change requests.
- `phases/reports/`: one report per finished phase (`PHASE-N-report.md`), with exit-criteria
  evidence and the user's approval date. Created at the end of Phase 0.

## Specs (contracts)

Written in Phase 0 (0.C, 0.D, 0.E) and approved by the user at the 0.X review gate.

| Spec | Content | Written by |
|---|---|---|
| [`specs/db-schema.md`](specs/db-schema.md) | Tables, columns, indexes, FKs; matches `crates/manthan-db/migrations/0001_init.sql` | 0.C |
| [`specs/api.md`](specs/api.md) | Every Phase 1 endpoint: method, path, auth, request/response, errors | 0.C |
| [`specs/streaming.md`](specs/streaming.md) | SSE framing, keep-alives, queue position, disconnect behaviour | 0.C |
| [`specs/flags.md`](specs/flags.md) | Phase 1 flag catalogue: key, type, default, scopes, visibility | 0.C |
| [`specs/config.md`](specs/config.md) | Every `manthan.toml` key, type, default, env var; secrets list | 0.C |
| [`specs/errors.md`](specs/errors.md) | Error codes: HTTP status, `type`, `code`, when | 0.C |
| [`specs/interfaces.md`](specs/interfaces.md) | Trait signatures: `Backend`, `Mailer`, `FlagSource`, `Clock`, repositories | 0.C |
| [`specs/threat-model.md`](specs/threat-model.md) | Assets, trust boundaries, STRIDE, mitigations and their tests | 0.D |
| [`specs/test-models.md`](specs/test-models.md) | Chosen test models, licences, checksums, measured speed on the M4 | 0.E |

## Architecture Decision Records

See [`adr/README.md`](adr/README.md) for the index (ADR-0001 … ADR-0016), the template and how to
supersede a decision.

## Conventions

- Diagrams: write Mermaid, then run `python3 scripts/render_diagrams.py <file.md>` so a PNG sits
  above the source (the user's Markdown viewer does not render Mermaid).
- No hard-coded domains, ports or model names in docs presented as fixed choices: they come from
  config (`docs/specs/config.md`) or flags (`docs/specs/flags.md`).
