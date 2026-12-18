# Phase 7 — Agent Platform + Scale

**Goal:** Manthan Server becomes an agent platform (ARCHITECTURE-PLAN §7.2): central MCP gateway, a skills/plugin registry, managed policy, server-side tools, remote agents that run in sandboxes on the server, plus scale-out and optional billing.

**Entry criteria:** Phases 3 and 4 done.
**Read first:** ARCHITECTURE-PLAN §7.2, §7.3, §8.
**Detail level:** coordinator expands to checklists at phase start.

---

![PHASE-7-platform-scale diagram 1](img/PHASE-7-platform-scale-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["7.0 Contract step<br/>runner protocol · registry formats · policy schema"] --> A & B & C & D & E
    A["7.A MCP gateway"]
    B["7.B Skills + plugin registry"]
    C["7.C Managed policy push"]
    D["7.D Server-side tools + code execution"]
    E["7.E Remote agent runners"]
    A & B & C & D & E --> F["7.F Scale-out + multi-region"]
    F --> G["7.G Billing (optional) + A2A"]
    G --> V["7.V Verification"]
```

</details>

### 7.A MCP gateway
- Admins register MCP servers once; per-user OAuth tokens in an encrypted vault (KMS/Vault); per-tool RBAC; every call audited; exposed to clients as one MCP endpoint.

### 7.B Skills + plugin registry
- Org-private marketplace: publish, version, sign (cosign), review/approve; clients sync from it.

### 7.C Managed policy
- `/admin/policy`: allowed models, permission rules, hooks, allowed MCP servers, bypass-mode ban; pushed to all clients, cannot be overridden locally.

### 7.D Server-side tools
- `web_search` (SearXNG or a paid API), `web_fetch`, `code_execution` in Firecracker microVMs or gVisor pods, server `memory` tool; Batch API.

### 7.E Remote agent runners
- Manthan Agent Core in per-session sandboxed pods: clone repo, work, open a PR; attach from CLI/editor/web/phone; teleport sessions local ↔ remote; cron- and webhook-triggered agents (e.g. CI failure → agent), approvals pushed to the user.

### 7.F Scale-out
- Multi-node GPU pools, autoscaling on KV usage and queue depth, multi-region gateways, model weights on object storage with local NVMe cache.

### 7.G Billing + A2A (optional)
- Usage-based billing (only if the user decides to charge), invoices, budgets.
- A2A protocol endpoint so Manthan agents interoperate with other vendors' agents.

## Exit criteria
1. An org admin registers the GitHub MCP server once; two users use it with their own GitHub identity; calls are audited.
2. A remote agent triggered by a failing CI run opens a fix PR, with the approval requested on the user's phone/web.
3. A plugin published to the private registry installs on all client surfaces.
4. Code-execution sandbox passes an escape test suite.
5. Scale test across ≥2 GPU nodes with autoscaling; report written.
