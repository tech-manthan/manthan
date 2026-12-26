// The web chat's features per plan, read from the same flag rules the Feature flags page shows
// (docs/specs/api.md § Flags): rules are tried by priority (lower first; database rules before
// config-file rules of the same priority) and the first that matches wins over every layer.
// A rule matches only when all of its conditions do, so one with roles, people or a percentage
// applies to some people of a plan only. Pure, no requests.
import type { FlagRule, FlagView, Json, RuleMatch } from '../../lib/api/types';

export interface ChatFeature {
  key: string;
  label: string;
}

/** The features of the web chat that a plan can have, in the order of the docs page. */
export const CHAT_FEATURES: ChatFeature[] = [
  { key: 'chat.projects.enabled', label: 'Projects' },
  { key: 'chat.search.enabled', label: 'Search chats' },
  { key: 'chat.export.enabled', label: 'Export a chat' },
  { key: 'chat.branches.enabled', label: 'Edit and answer again' },
  { key: 'chat.custom_instructions.enabled', label: 'Personal instructions' },
  { key: 'chat.slash_commands.enabled', label: 'Slash commands' },
  { key: 'chat.quota_meter.enabled', label: 'Quota meter' },
  { key: 'chat.uploads.enabled', label: 'Uploads' },
  { key: 'chat.share.org.enabled', label: 'Share in the organisation' },
  { key: 'chat.share.public.enabled', label: 'Public share links' },
  { key: 'chat.tools.web_search.enabled', label: 'Web search' },
  { key: 'chat.tools.fetch_page.enabled', label: 'Read a web page' },
  { key: 'chat.tools.run_code.enabled', label: 'Run code in a sandbox' },
  { key: 'chat.tools.mcp.enabled', label: 'Connectors (MCP)' },
  { key: 'chat.artifacts.enabled', label: 'Side panel for code and documents' },
  { key: 'chat.voice.mode', label: 'Voice input' },
  { key: 'chat.memory.enabled', label: 'Memory' },
  { key: 'features.reasoning_content', label: 'Show the model’s thinking' },
];

/** What the description of a rule made on the web chat page says. */
export const RULE_NOTE = 'Set on the web chat page';

/** Rules in the order the server tries them; disabled ones are left out. */
export function ordered(rules: FlagRule[] = []): FlagRule[] {
  return rules
    .filter((r) => r.enabled)
    .slice()
    .sort((a, b) => a.priority - b.priority || Number(a.source === 'file') - Number(b.source === 'file') || a.created_at - b.created_at || a.id.localeCompare(b.id));
}

/** Conditions other than plans narrow a rule to some people. */
function narrowed(m: RuleMatch): boolean {
  return !!(m.users?.length || m.roles?.length || m.percent !== undefined && m.percent !== null);
}

function empty(m: RuleMatch): boolean {
  return !m.plans && !m.users && !m.roles && (m.percent === undefined || m.percent === null);
}

/** A database rule for exactly this one plan: the kind this page writes and may change. */
export function isPlanRule(r: FlagRule, plan: string): boolean {
  const m = r.match;
  return r.source === 'db' && !narrowed(m) && m.plans?.length === 1 && m.plans[0] === plan;
}

export interface PlanValue {
  value: Json;
  /** `base`: no rule, the value everyone gets; `own`: this plan's own rule; `rule`: another rule. */
  from: 'base' | 'own' | 'rule';
  rule?: FlagRule;
  /** Some people of the plan get something else, through a rule with roles, people or a percentage. */
  partial: boolean;
}

/** The value people on `plan` get, and which rule (if any) decides it. */
export function planValue(flag: Pick<FlagView, 'value' | 'rules'>, plan: string): PlanValue {
  let partial = false;
  for (const r of ordered(flag.rules)) {
    const m = r.match;
    if (empty(m)) continue; // never matches anyone
    if (m.plans && !m.plans.includes(plan)) continue;
    if (narrowed(m)) {
      partial = true;
      continue;
    }
    return { value: r.value, from: isPlanRule(r, plan) ? 'own' : 'rule', rule: r, partial };
  }
  return { value: flag.value, from: 'base', partial };
}

/** The write that gives `plan` the value `next`, as the Feature flags page would show it. */
export type PlanWrite =
  | { kind: 'create'; body: { match: RuleMatch; value: Json; enabled: true; description: string } }
  | { kind: 'update'; id: string; value: Json }
  | { kind: 'delete'; id: string }
  | { kind: 'none' };

/**
 * Same as everyone → the plan's own rule is removed (or none made); different → its own rule is
 * made or changed. A cell decided by another rule is not written here (`none`): it is changed
 * on the Feature flags page.
 */
export function planWrite(flag: Pick<FlagView, 'value' | 'rules'>, plan: string, next: Json): PlanWrite {
  const now = planValue(flag, plan);
  if (now.from === 'rule') return { kind: 'none' };
  const same = JSON.stringify(next) === JSON.stringify(flag.value);
  if (now.from === 'own' && now.rule) {
    if (same) return { kind: 'delete', id: now.rule.id };
    if (JSON.stringify(next) === JSON.stringify(now.value)) return { kind: 'none' };
    return { kind: 'update', id: now.rule.id, value: next };
  }
  if (same) return { kind: 'none' };
  return { kind: 'create', body: { match: { plans: [plan] }, value: next, enabled: true, description: RULE_NOTE } };
}
