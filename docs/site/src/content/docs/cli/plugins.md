---
title: Plugins
description: Install bundles of skills, commands, hooks, agents, output styles and MCP servers from marketplaces, checked by signature.
sidebar:
  order: 13
---

:::note[Early release]
Plugins are off by default. Keys may still change before the first release.
:::

A plugin is a folder that bundles [skills](../skills/), [custom commands](../custom-commands/),
[hooks](../hooks/), custom agents, [output styles](../output-styles/) and MCP servers. Plugins
come from marketplaces: a git repository, a folder, or the URL of a `marketplace.json`.

```toml
[plugins]
enabled = true
require_signature = true       # refuse plugins without a trusted signature
trusted_keys = ["<base64 Ed25519 public key>"]   # whose signatures are trusted
```

With the defaults nothing installs: signatures are required and no key is trusted yet. Add the
public keys of the publishers you trust, or set `require_signature = false` to install unsigned
plugins (they are listed as `(unsigned)`).

## Commands

```sh
manthan plugin marketplace add ./my-marketplace          # a folder
manthan plugin marketplace add https://git.example.org/acme/plugins.git --ref v2
manthan plugin marketplace add https://plugins.example.org/marketplace.json
manthan plugin marketplace list
manthan plugin install review-kit@acme                   # <plugin>@<marketplace>
manthan plugin enable review-kit@acme
manthan plugin disable review-kit@acme
manthan plugin update review-kit@acme
manthan plugin uninstall review-kit@acme
manthan plugin list
```

In the interface, `/plugin` shows the plugins of this session, and `/plugin <action>` runs the
same actions (`/plugin install review-kit@acme`). Changes apply from the next session.

- Git marketplaces are fetched with your `git` program (shallow, no prompts, the `ext::`
  transport refused). A URL marketplace can only point its plugins at git repositories.
- Installed plugins live in `~/.manthan/plugins/<marketplace>/<plugin>/<version>/`. On/off is
  `enabledPlugins` in `~/.manthan/settings.json` (any settings file may set it, including the
  managed one).
- Each time a session starts, an enabled plugin's files are checked against what was installed,
  and its signature again when signatures are required. A changed plugin is not loaded.
- An organization can limit the marketplaces that may be added with the server flag
  `agent.plugins.allowed_marketplaces` (names or sources).
- Settings files may list marketplaces under `extraKnownMarketplaces`, so a project can name the
  marketplace its plugins come from.

## Making a plugin

```
review-kit/
  .manthan-plugin/plugin.json      # {"name": "review-kit", "version": "1.0.0", "description": "…"}
  .manthan-plugin/plugin.sig       # written by `manthan plugin sign`
  skills/<name>/SKILL.md
  commands/*.md
  agents/*.md
  output-styles/*.md
  hooks/hooks.json                 # {"hooks": {…}}, as in a settings file
  .mcp.json                        # {"mcpServers": {…}}
```

`plugin.json` may also name extra folders (`commands`, `agents`, `skills`, `outputStyles`,
inside the plugin), and give `hooks` and `mcpServers` inline or as a path. In hook commands and
MCP server settings, `${MANTHAN_PLUGIN_ROOT}` is the plugin's installed folder. The plugin's
skills and commands are named `<plugin>:<name>`.

A marketplace is a folder or repository with `.manthan-plugin/marketplace.json`:

```json
{
  "name": "acme",
  "owner": { "name": "Acme" },
  "plugins": [
    { "name": "review-kit", "source": "./plugins/review-kit", "description": "Review helpers",
      "version": "1.0.0", "sha256": "<optional digest of the plugin's files>" },
    { "name": "deploy-kit", "source": { "source": "git", "url": "https://git.example.org/acme/deploy-kit.git" } }
  ]
}
```

### Signing

```sh
manthan plugin keygen --out ~/keys/acme-plugins.pem       # prints the public key
manthan plugin sign ./plugins/review-kit --key ~/keys/acme-plugins.pem
manthan plugin verify ./plugins/review-kit --key <public key>
```

The signature covers every file of the plugin (their paths and SHA-256 digests; symbolic links
are refused). Sign again after every change. Keep the private key out of the repository.
