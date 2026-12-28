# ADR-0026: Extension file formats compatible with other coding agents; signed plugins

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §7.1, §11

## Context

Hooks, skills, slash commands, custom agents, plugins and marketplaces have de facto formats
that users already have files for. We need a YAML parser for front matter and a way to trust
plugins.

## Decision

- Keep the established shapes (hook stdin JSON in snake_case, output in camelCase, exit code 2
  blocks; `SKILL.md` with `name`/`description`; command and agent Markdown with front matter;
  `plugin.json`, `marketplace.json`) under `.manthan/` and `.manthan-plugin/`.
- Front matter parsed with `yaml_serde` (MIT OR Apache-2.0, maintained successor of serde_yaml).
- Plugins may carry `plugin.sig`: Ed25519 (existing `ed25519-dalek`) over a sorted
  SHA-256 tree digest. `require_signature` defaults to true with an empty trusted key list, so
  nothing installs until the user trusts a key.
- Git sources are fetched with the `git` program; no git library.
- Spec: `docs/specs/agent-extensions.md`; crate `manthan-extensibility`.

## Consequences

- Existing hooks and skills work after a folder rename; differences are listed in the spec.
- Signing tools (`manthan plugin sign`) are part of 4.D.

## Alternatives considered

- **serde_yaml / serde_yml:** unmaintained / advisory.
- **TOML front matter:** incompatible with every existing file.
- **Unsigned plugins with a hash pin only:** pins do not say who made the plugin.
