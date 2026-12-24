---
title: Upgrades
description: Upgrade Manthan Server to a new build safely.
sidebar:
  order: 13
---

This page shows how to move to a new version of Manthan Server without losing data.

1. **Build the new version** from the updated source (see the install page for your OS),
   including `just web` if the web console changed. Optionally install a newer `llama-server`.
2. **Back up** the data folder ([Backups](../backups/)).
3. **Tell people** (optional): turn on maintenance mode so clients get a clear message:
   `manthan-server --config <config> flags set ops.maintenance.enabled true`.
4. **Stop the service**:
   - macOS: `launchctl bootout gui/$(id -u)/local.manthan.server`
   - Linux: `sudo systemctl stop manthan-server`
   - Windows: `Stop-Service ManthanServer`
5. **Replace the binary**, then apply database migrations (as the service user on Linux):

   ```bash
   manthan-server --config <config> migrate
   ```

6. **Start the service** again (macOS: `deploy/macos/install.sh --config <config>`; Linux:
   `sudo systemctl start manthan-server`; Windows: `Start-Service ManthanServer`).
7. **Check**: `manthan-server --config <config> doctor`, then clear maintenance mode with
   `flags clear ops.maintenance.enabled`.

`manthan-server version` prints the version; the admin **Dashboard** shows the running one.

Signed-in browser sessions survive an upgrade; clients refresh their access token once after the
restart.
