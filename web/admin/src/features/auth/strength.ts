// A rough strength hint shown under new-password fields (four bars, in words too). The server
// is the authority: it checks the length and its breached-password list.

export interface Strength {
  score: 0 | 1 | 2 | 3 | 4;
  label: 'Too short' | 'Weak' | 'Fair' | 'Good' | 'Strong';
}

const LABELS = ['Too short', 'Weak', 'Fair', 'Good', 'Strong'] as const;

export function passwordStrength(pw: string, min: number): Strength {
  const len = [...pw].length;
  if (len < min) return { score: 0, label: LABELS[0] };
  const classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9\s]/].filter((r) => r.test(pw)).length;
  const words = pw.trim().split(/[\s\-_.]+/).filter((w) => w.length >= 3).length;
  let score = 1;
  if (len >= min + 4) score += 1;
  if (words >= 3 || classes >= 4) score += 1;
  if (len >= 22) score += 1;
  const s = Math.min(4, score) as Strength['score'];
  return { score: s, label: LABELS[s] };
}
