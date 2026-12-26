// Colour helpers for the runtime theme: strict hex parsing and WCAG 2 contrast.

/** `#rgb` or `#rrggbb` → [r, g, b] 0–255, or null for anything else (no names, no CSS). */
export function parseHex(value: string): [number, number, number] | null {
  const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(value.trim());
  if (!m) return null;
  let h = m[1]!;
  if (h.length === 3) h = [...h].map((c) => c + c).join('');
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as [number, number, number];
}

export function isHex(value: unknown): value is string {
  return typeof value === 'string' && parseHex(value) !== null;
}

function toHex([r, g, b]: [number, number, number]): string {
  return `#${[r, g, b].map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, '0')).join('').toUpperCase()}`;
}

/** Relative luminance (WCAG 2.x). */
export function luminance(hex: string): number {
  const rgb = parseHex(hex);
  if (!rgb) return 0;
  const [r, g, b] = rgb.map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Contrast ratio between two colours, 1–21. */
export function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

/**
 * The accent to use where white text sits on it: the accent itself if white already reaches
 * `min` (4.5:1), otherwise the accent darkened step by step (keeping its hue) until it does.
 */
export function accentInk(accent: string, min = 4.5): string {
  const rgb = parseHex(accent);
  if (!rgb) return '#17181A';
  if (contrast(accent, '#FFFFFF') >= min) return accent;
  for (let f = 0.98; f > 0; f -= 0.02) {
    const c = toHex(rgb.map((v) => v * f) as [number, number, number]);
    if (contrast(c, '#FFFFFF') >= min) return c;
  }
  return '#000000';
}
