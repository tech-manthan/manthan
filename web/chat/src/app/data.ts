// Shared queries: the person, their flags, models, chat settings.
import { useQuery } from '@tanstack/react-query';
import { ep } from '../lib/api/endpoints';
import { qk } from '../lib/query';
import type { Model } from '../lib/api/types';

export function useMe() {
  return useQuery({ queryKey: qk.me, queryFn: () => ep.me(), staleTime: 30_000, refetchInterval: 60_000 });
}

export function useFlags() {
  const q = useQuery({ queryKey: qk.flags, queryFn: () => ep.flags(), staleTime: 60_000 });
  const flags = q.data?.flags ?? {};
  return {
    loaded: q.isSuccess,
    on: (key: string): boolean => flags[key] === true,
    value: (key: string): unknown => flags[key],
  };
}

/** Chat models the plan allows, as `/v1/models` lists them. */
export function useModels() {
  return useQuery({
    queryKey: qk.models,
    queryFn: () => ep.models(),
    staleTime: 60_000,
    select: (page) =>
      page.data.filter((m: Model) => {
        const caps = m.manthan?.capabilities;
        return !caps || caps.length === 0 || caps.includes('chat');
      }),
  });
}

export function useSettings() {
  return useQuery({ queryKey: qk.settings, queryFn: () => ep.settings(), staleTime: 30_000 });
}

/** "General chat · tools · 32k" */
export function describeModel(m: Model): string {
  const caps = m.manthan?.capabilities ?? [];
  const bits: string[] = [];
  bits.push(caps.includes('vision') ? 'Reads images' : 'Chat');
  if (caps.includes('tools')) bits.push('tools');
  const ctx = m.manthan?.max_context;
  if (ctx) bits.push(ctx >= 1024 ? `${Math.round(ctx / 1024)}k` : String(ctx));
  return bits.join(' · ');
}

export function compact(n: number): string {
  if (n < 1000) return String(n);
  if (n < 10_000) return `${(n / 1000).toFixed(1)}k`;
  return `${Math.round(n / 1000)}k`;
}
