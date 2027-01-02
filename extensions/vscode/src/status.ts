// The status bar text: model, permission mode and tokens. Pure.

import type { ViewState } from './state.ts';

/** Human names of the permission modes. */
export const MODE_LABELS: Record<string, string> = {
  plan: 'Plan',
  default: 'Ask',
  'accept-edits': 'Accept edits',
  auto: 'Auto',
  bypass: 'Bypass',
};

/** 1234 → `1.2k`, 1234567 → `1.2M`. */
export function compactNumber(n: number): string {
  if (n < 1000) return String(Math.round(n));
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0).replace(/\.0$/, '')}k`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
}

/** What the status bar item shows. */
export interface StatusView {
  text: string;
  tooltip: string;
  /** True when it should catch the eye (an approval waits, the agent failed). */
  warning: boolean;
}

/** Status bar text for a state. */
export function statusView(state: ViewState): StatusView {
  if (state.connection === 'starting') return { text: '$(loading~spin) Manthan', tooltip: 'Starting the agent', warning: false };
  if (state.connection === 'failed' || state.connection === 'stopped') {
    return { text: '$(error) Manthan', tooltip: state.problem ?? 'The agent is not running', warning: true };
  }
  const t = state.thread;
  const parts: string[] = [];
  const icon = state.approvals.length > 0 || state.questions.length > 0 ? '$(bell-dot)' : state.running ? '$(sync~spin)' : '$(hubot)';
  parts.push(icon);
  if (t?.model) parts.push(t.model.split('/').slice(1).join('/') || t.model);
  if (t) parts.push(MODE_LABELS[t.mode] ?? t.mode);
  const ctx = state.usage.context;
  if (ctx && ctx.limit_tokens > 0) {
    const pct = Math.round((ctx.used_tokens / ctx.limit_tokens) * 100);
    parts.push(`${compactNumber(ctx.used_tokens)}/${compactNumber(ctx.limit_tokens)} (${pct}%)`);
  } else if (state.usage.totalTokens > 0) parts.push(`${compactNumber(state.usage.totalTokens)} tokens`);
  const tip = [
    t ? `Model: ${t.model || 'from config.toml'}` : 'No conversation yet',
    t ? `Mode: ${MODE_LABELS[t.mode] ?? t.mode} (click to change)` : '',
    ctx ? `Context: ${ctx.used_tokens} of ${ctx.limit_tokens} tokens${ctx.exact ? '' : ' (estimate)'}` : '',
    state.usage.totalTokens > 0 ? `Used in this conversation: ${state.usage.totalTokens} tokens` : '',
    state.approvals.length > 0 ? `${state.approvals.length} approval(s) waiting` : '',
  ].filter(Boolean);
  return { text: parts.join(' '), tooltip: tip.join('\n'), warning: state.approvals.length > 0 };
}
