import { describe, expect, it } from 'vitest';
import type { FlagRule, Json, RuleMatch } from '../../lib/api/types';
import { ordered, planValue, planWrite, RULE_NOTE } from './webChatText';

const rule = (id: string, match: RuleMatch, value: Json, over: Partial<FlagRule> = {}): FlagRule => ({
  id, flag: 'chat.projects.enabled', priority: 100, match, value, enabled: true, description: '', source: 'db', created_by: null, created_at: 1, updated_at: 1, ...over,
});

describe('per-plan values from flag rules', () => {
  it('uses the value everyone gets when no rule matches the plan', () => {
    expect(planValue({ value: false, rules: [rule('r1', { plans: ['team'] }, true)] }, 'member')).toEqual({ value: false, from: 'base', partial: false });
  });

  it('finds the plan’s own rule, and a shared or file rule as another rule', () => {
    expect(planValue({ value: false, rules: [rule('r1', { plans: ['team'] }, true)] }, 'team')).toMatchObject({ value: true, from: 'own' });
    expect(planValue({ value: false, rules: [rule('r1', { plans: ['team', 'pro'] }, true)] }, 'pro')).toMatchObject({ value: true, from: 'rule' });
    expect(planValue({ value: false, rules: [rule('rul_file_0', { plans: ['team'] }, true, { source: 'file' })] }, 'team')).toMatchObject({ from: 'rule' });
  });

  it('tries rules by priority, database before file, and skips disabled ones', () => {
    const rules = [
      rule('late', { plans: ['team'] }, false, { priority: 200 }),
      rule('file', { plans: ['team'] }, 'file', { priority: 50, source: 'file' }),
      rule('db', { plans: ['team'] }, 'db', { priority: 50 }),
      rule('off', { plans: ['team'] }, 'off', { priority: 1, enabled: false }),
    ];
    expect(ordered(rules).map((r) => r.id)).toEqual(['db', 'file', 'late']);
    expect(planValue({ value: false, rules }, 'team')).toMatchObject({ value: 'db', from: 'own' });
  });

  it('marks a plan where a rule with roles, people or a percentage changes some people', () => {
    const rules = [rule('r1', { plans: ['team'], roles: ['admin'] }, true, { priority: 10 }), rule('r2', { percent: 10 }, true, { priority: 20 })];
    expect(planValue({ value: false, rules }, 'team')).toEqual({ value: false, from: 'base', partial: true });
    expect(planValue({ value: false, rules: [rules[1]!] }, 'member').partial).toBe(true);
  });
});

describe('writes for a per-plan change', () => {
  it('makes a rule for the plan when it should differ', () => {
    expect(planWrite({ value: false, rules: [] }, 'team', true)).toEqual({
      kind: 'create', body: { match: { plans: ['team'] }, value: true, enabled: true, description: RULE_NOTE },
    });
  });

  it('changes the plan’s own rule, or removes it when it goes back to everyone’s value', () => {
    const flag = { value: 'off', rules: [rule('r1', { plans: ['team'] }, 'server')] };
    expect(planWrite(flag, 'team', 'browser')).toEqual({ kind: 'update', id: 'r1', value: 'browser' });
    expect(planWrite(flag, 'team', 'off')).toEqual({ kind: 'delete', id: 'r1' });
    expect(planWrite(flag, 'team', 'server')).toEqual({ kind: 'none' });
  });

  it('writes nothing for a plan decided by another rule, or with no change', () => {
    expect(planWrite({ value: false, rules: [rule('r1', { plans: ['team', 'pro'] }, true)] }, 'team', false)).toEqual({ kind: 'none' });
    expect(planWrite({ value: false, rules: [] }, 'team', false)).toEqual({ kind: 'none' });
  });
});
