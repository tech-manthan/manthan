// A small Markdown parser for answers: blocks and inline spans as plain data, rendered by
// components/Markdown.tsx as React elements. No HTML from the model is ever inserted as HTML.

export type Inline =
  | { t: 'text'; v: string }
  | { t: 'code'; v: string }
  | { t: 'strong'; c: Inline[] }
  | { t: 'em'; c: Inline[] }
  | { t: 'link'; href: string; c: Inline[] }
  | { t: 'br' };

export type Block =
  | { t: 'p'; c: Inline[] }
  | { t: 'h'; level: 1 | 2 | 3 | 4; c: Inline[] }
  | { t: 'code'; lang: string; v: string; open: boolean }
  | { t: 'ul' | 'ol'; items: Inline[][]; start: number }
  | { t: 'quote'; c: Block[] }
  | { t: 'table'; head: Inline[][]; rows: Inline[][][] }
  | { t: 'hr' };

/** Links the page may open: web pages and mail only. */
export function safeHref(raw: string): string | null {
  const href = raw.trim();
  if (/^(https?:|mailto:)/i.test(href) && !/[\s<>"']/.test(href)) return href;
  return null;
}

export function inline(src: string): Inline[] {
  const out: Inline[] = [];
  let text = '';
  const flush = (): void => {
    if (text) out.push({ t: 'text', v: text });
    text = '';
  };
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '\\' && i + 1 < src.length && /[\\`*_[\]()#+\-.!|]/.test(src[i + 1] ?? '')) {
      text += src[i + 1];
      i += 2;
      continue;
    }
    if (ch === '`') {
      const end = src.indexOf('`', i + 1);
      if (end > i) {
        flush();
        out.push({ t: 'code', v: src.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    if ((ch === '*' || ch === '_') && src[i + 1] === ch) {
      const end = src.indexOf(ch + ch, i + 2);
      if (end > i + 2) {
        flush();
        out.push({ t: 'strong', c: inline(src.slice(i + 2, end)) });
        i = end + 2;
        continue;
      }
    }
    if (ch === '*' || (ch === '_' && (i === 0 || /\W/.test(src[i - 1] ?? '')))) {
      const end = src.indexOf(ch, i + 1);
      if (end > i + 1 && src[i + 1] !== ' ') {
        flush();
        out.push({ t: 'em', c: inline(src.slice(i + 1, end)) });
        i = end + 1;
        continue;
      }
    }
    if (ch === '[') {
      const close = src.indexOf('](', i);
      const end = close > 0 ? src.indexOf(')', close + 2) : -1;
      if (close > i && end > close) {
        const href = safeHref(src.slice(close + 2, end));
        if (href) {
          flush();
          out.push({ t: 'link', href, c: inline(src.slice(i + 1, close)) });
          i = end + 1;
          continue;
        }
      }
    }
    if (ch === '\n') {
      flush();
      out.push({ t: 'br' });
      i += 1;
      continue;
    }
    text += ch;
    i += 1;
  }
  flush();
  return out;
}

const cells = (line: string): string[] =>
  line
    .trim()
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((c) => c.trim());

export function parse(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const blocks: Block[] = [];
  let i = 0;
  let para: string[] = [];
  const endPara = (): void => {
    if (para.length) blocks.push({ t: 'p', c: inline(para.join('\n')) });
    para = [];
  };
  while (i < lines.length) {
    const line = lines[i] ?? '';
    const fence = /^\s*(```+|~~~+)\s*([\w+#.-]*)/.exec(line);
    if (fence) {
      endPara();
      const mark = fence[1] ?? '```';
      const body: string[] = [];
      i += 1;
      let open = true;
      while (i < lines.length) {
        if ((lines[i] ?? '').trim().startsWith(mark)) {
          open = false;
          i += 1;
          break;
        }
        body.push(lines[i] ?? '');
        i += 1;
      }
      blocks.push({ t: 'code', lang: (fence[2] ?? '').toLowerCase(), v: body.join('\n'), open });
      continue;
    }
    if (!line.trim()) {
      endPara();
      i += 1;
      continue;
    }
    const h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      endPara();
      const level = Math.min(4, (h[1] ?? '#').length) as 1 | 2 | 3 | 4;
      blocks.push({ t: 'h', level, c: inline((h[2] ?? '').replace(/\s+#+\s*$/, '')) });
      i += 1;
      continue;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      endPara();
      blocks.push({ t: 'hr' });
      i += 1;
      continue;
    }
    if (/^\s*>/.test(line)) {
      endPara();
      const body: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i] ?? '')) {
        body.push((lines[i] ?? '').replace(/^\s*>\s?/, ''));
        i += 1;
      }
      blocks.push({ t: 'quote', c: parse(body.join('\n')) });
      continue;
    }
    const bullet = /^\s*([-*+]|\d+[.)])\s+/.exec(line);
    if (bullet) {
      endPara();
      const ordered = /\d/.test(bullet[1] ?? '');
      const start = ordered ? Number.parseInt(bullet[1] ?? '1', 10) : 1;
      const items: string[] = [];
      while (i < lines.length) {
        const l = lines[i] ?? '';
        const m = /^\s*([-*+]|\d+[.)])\s+(.*)$/.exec(l);
        if (m && /\d/.test(m[1] ?? '') === ordered) items.push(m[2] ?? '');
        else if (l.trim() && /^\s{2,}/.test(l) && items.length) items[items.length - 1] += `\n${l.trim()}`;
        else break;
        i += 1;
      }
      blocks.push({ t: ordered ? 'ol' : 'ul', items: items.map(inline), start });
      continue;
    }
    if (line.includes('|') && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] ?? '')) {
      endPara();
      const head = cells(line).map(inline);
      i += 2;
      const rows: Inline[][][] = [];
      while (i < lines.length && (lines[i] ?? '').includes('|') && (lines[i] ?? '').trim()) {
        rows.push(cells(lines[i] ?? '').map(inline));
        i += 1;
      }
      blocks.push({ t: 'table', head, rows });
      continue;
    }
    para.push(line);
    i += 1;
  }
  endPara();
  return blocks;
}
