// Thinking: the model's reasoning before its answer (`features.reasoning_content`).
import type { Model, Part, StoredMessage } from './api/types';

/** Seconds between the first and the last piece of thinking, at least 1 once there was any. */
export function thoughtSeconds(first: number | null, last: number | null): number {
  if (first === null || last === null) return 0;
  return Math.max(1, Math.round((last - first) / 1000));
}

/** "Thought for 1 second" / "Thought for 12 seconds". */
export function thoughtLabel(seconds: number): string {
  return seconds <= 1 ? 'Thought for 1 second' : `Thought for ${seconds} seconds`;
}

/** The stored thinking of an answer, if any. */
export function reasoningOf(m: StoredMessage): Part | undefined {
  return m.content.find((p) => p.type === 'reasoning' && (p.text ?? '') !== '');
}

/** The thinking levels of the picker and what is sent as `reasoning_effort`. */
export const LEVELS = [
  { id: 'off', label: 'Off', effort: undefined },
  { id: 'normal', label: 'Normal', effort: 'medium' },
  { id: 'deep', label: 'Deep', effort: 'high' },
] as const;
export type Level = (typeof LEVELS)[number]['id'];

export function effortOf(level: Level): string | undefined {
  return LEVELS.find((l) => l.id === level)?.effort;
}

/** Models seen thinking in this tab, for models whose capabilities do not say so. */
const seen = new Set<string>();
export function sawThinking(model: string | null | undefined): void {
  if (model) seen.add(model);
}

/** Whether the level picker is shown for a model. */
export function thinks(model: Model | undefined, messages: StoredMessage[] = []): boolean {
  if (!model) return false;
  const caps = model.manthan?.capabilities ?? [];
  if (caps.includes('reasoning') || caps.includes('thinking')) return true;
  if (seen.has(model.id)) return true;
  return messages.some((m) => m.model === model.id && reasoningOf(m) !== undefined);
}
