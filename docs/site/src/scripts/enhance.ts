// Progressive enhancement for every docs page. Without it the pages still read fine: OS-specific
// code blocks show one after the other with their titles, reference tables show every row.
//
// 1. OS tabs: consecutive code blocks titled "macOS and Linux", "macOS", "Linux" or
//    "Windows (PowerShell)" become one block with tabs. The choice is remembered (local storage,
//    this site only) and applies to every tab group.
// 2. Reference filters: `<div class="ref-filter" data-filter-for="…">` in a generated reference
//    page becomes a text filter (plus toggles on the flags page) over its tables.

const OS_KEY = 'manthan-docs-os';
const LABELS: Record<string, string> = {
  'macOS and Linux': 'unix',
  macOS: 'mac',
  Linux: 'linux',
  'Windows (PowerShell)': 'windows',
};

function guessOs(): string {
  const p = navigator.platform || '';
  if (/^Win/i.test(p)) return 'windows';
  if (/Linux/i.test(p) && !/Android/i.test(navigator.userAgent)) return 'linux';
  return 'mac';
}

function storedOs(): string {
  try {
    return localStorage.getItem(OS_KEY) ?? guessOs();
  } catch {
    return guessOs();
  }
}

function fits(id: string, os: string): boolean {
  return id === os || (id === 'unix' && (os === 'mac' || os === 'linux'));
}

function titleOf(block: Element): string | undefined {
  const t = block.querySelector(':scope > figure > figcaption .title')?.textContent?.trim();
  return t && t in LABELS ? t : undefined;
}

interface Group {
  tabs: HTMLButtonElement[];
  panels: HTMLElement[];
  ids: string[];
}
const groups: Group[] = [];

function select(os: string, focus?: HTMLButtonElement) {
  for (const g of groups) {
    let at = g.ids.findIndex((id) => fits(id, os));
    if (at < 0) at = 0;
    g.tabs.forEach((t, i) => {
      t.setAttribute('aria-selected', String(i === at));
      t.tabIndex = i === at ? 0 : -1;
    });
    g.panels.forEach((p, i) => {
      p.hidden = i !== at;
    });
  }
  focus?.focus();
}

function osTabs() {
  let n = 0;
  for (const first of Array.from(document.querySelectorAll('.sl-markdown-content .expressive-code, .m-home .expressive-code'))) {
    if (first.closest('.m-os-tabs') || !titleOf(first)) continue;
    const blocks: HTMLElement[] = [first as HTMLElement];
    let next = first.nextElementSibling;
    while (next && next.classList.contains('expressive-code') && titleOf(next)) {
      blocks.push(next as HTMLElement);
      next = next.nextElementSibling;
    }
    if (blocks.length < 2) continue;
    n += 1;
    const wrap = document.createElement('div');
    wrap.className = 'm-os-tabs';
    const list = document.createElement('div');
    list.className = 'm-os-tablist not-content';
    list.setAttribute('role', 'tablist');
    list.setAttribute('aria-label', 'Operating system');
    first.before(wrap);
    wrap.append(list);
    const g: Group = { tabs: [], panels: [], ids: [] };
    blocks.forEach((b, i) => {
      const label = titleOf(b)!;
      const tab = document.createElement('button');
      tab.type = 'button';
      tab.className = 'm-os-tab';
      tab.id = `m-os-${n}-${i}`;
      tab.setAttribute('role', 'tab');
      tab.setAttribute('aria-controls', `m-os-${n}-${i}-panel`);
      tab.textContent = label;
      b.id = `m-os-${n}-${i}-panel`;
      b.setAttribute('role', 'tabpanel');
      b.setAttribute('aria-labelledby', tab.id);
      b.classList.add('m-os-panel');
      list.append(tab);
      wrap.append(b);
      g.tabs.push(tab);
      g.panels.push(b);
      g.ids.push(LABELS[label]);
      tab.addEventListener('click', () => {
        const id = LABELS[label];
        const current = storedOs();
        const os = id === 'unix' ? (fits('unix', current) ? current : 'mac') : id;
        try {
          localStorage.setItem(OS_KEY, os);
        } catch {
          /* private mode: the choice lasts for this page only */
        }
        select(os);
      });
      tab.addEventListener('keydown', (e) => {
        if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
        e.preventDefault();
        const to = g.tabs[(i + (e.key === 'ArrowRight' ? 1 : g.tabs.length - 1)) % g.tabs.length];
        to.click();
        to.focus();
      });
    });
    groups.push(g);
  }
  if (groups.length > 0) select(storedOs());
}

const FLAG_TOGGLES: [string, string][] = [
  ['cv', 'Seen by clients'],
  ['rr', 'Needs a restart'],
  ['target', 'Can target people'],
];

function filters() {
  for (const host of Array.from(document.querySelectorAll<HTMLElement>('.ref-filter[data-filter-for]'))) {
    const kind = host.dataset.filterFor ?? '';
    const tables = Array.from(document.querySelectorAll<HTMLTableElement>(`table[data-ref="${kind}"]`));
    const rows = tables.flatMap((t) => Array.from(t.tBodies[0]?.rows ?? []));
    const input = document.createElement('input');
    input.type = 'search';
    input.className = 'ref-filter-input';
    input.placeholder = kind === 'api' ? 'Filter by path or description' : 'Filter by key or description';
    input.setAttribute('aria-label', input.placeholder);
    const box = document.createElement('div');
    box.className = 'ref-filter-bar not-content';
    box.append(input);
    const on = new Set<string>();
    if (kind === 'flags') {
      for (const [key, label] of FLAG_TOGGLES) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'ref-toggle';
        b.textContent = label;
        b.setAttribute('aria-pressed', 'false');
        b.addEventListener('click', () => {
          if (on.has(key)) on.delete(key);
          else on.add(key);
          b.setAttribute('aria-pressed', String(on.has(key)));
          apply();
        });
        box.append(b);
      }
    }
    const count = document.createElement('span');
    count.className = 'ref-filter-count';
    count.setAttribute('aria-live', 'polite');
    box.append(count);
    host.append(box);
    const text = rows.map((r) => (r.textContent ?? '').toLowerCase());
    const apply = () => {
      const words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
      let shown = 0;
      rows.forEach((r, i) => {
        const ok = words.every((w) => text[i].includes(w)) && [...on].every((k) => r.dataset[k] === '1');
        r.hidden = !ok;
        if (ok) shown += 1;
      });
      for (const t of tables) {
        const any = Array.from(t.tBodies[0]?.rows ?? []).some((r) => !r.hidden);
        const scroll = t.closest('.ref-scroll') as HTMLElement | null;
        if (scroll) scroll.hidden = !any;
      }
      count.textContent = words.length || on.size ? `${shown} of ${rows.length}` : `${rows.length} in all`;
    };
    input.addEventListener('input', apply);
    apply();
  }
}

osTabs();
filters();
