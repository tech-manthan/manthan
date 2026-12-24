import { describe, expect, it } from 'vitest';
import { dayBars, median, periodRange, toCsv, totals } from './usageText';

const b = (bucket: string, requests: number, p = 10, c = 5, errors = 0) => ({ bucket, requests, prompt_tokens: p, completion_tokens: c, errors, cancelled: 0, rejected: 0 });

describe('usage helpers', () => {
  it('turns a period into a range ending now and starting at local midnight', () => {
    const now = new Date(2026, 11, 24, 15, 30);
    const today = periodRange('today', now);
    expect(new Date(today.from * 1000).getHours()).toBe(0);
    expect(today.to).toBe(Math.floor(now.getTime() / 1000));
    const week = periodRange('7d', now);
    expect(new Date(week.from * 1000).getDate()).toBe(18);
  });

  it('adds up buckets', () => {
    expect(totals([b('a', 2, 10, 5, 1), b('b', 3, 1, 1)])).toEqual({ requests: 5, tokens: 17, errors: 1 });
  });

  it('takes the median', () => {
    expect(median([])).toBeNull();
    expect(median([5, 1, 3])).toBe(3);
    expect(median([1, 2, 3, 4])).toBe(2.5);
  });

  it('fills in UTC days without requests', () => {
    const from = Date.UTC(2026, 11, 20, 3) / 1000;
    const to = Date.UTC(2026, 11, 22, 12) / 1000;
    const bars = dayBars([b('2026-12-21', 4)], from, to);
    expect(bars.map((x) => [x.day, x.tokens])).toEqual([['2026-12-20', 0], ['2026-12-21', 15], ['2026-12-22', 0]]);
  });

  it('writes CSV with quoting and no spreadsheet formulas', () => {
    const csv = toCsv([{ a: 'x,y', b: '=HYPERLINK("e")', c: 3 }], ['a', 'b', 'c']);
    expect(csv).toBe('a,b,c\r\n"x,y","\'=HYPERLINK(""e"")",3\r\n');
  });
});
