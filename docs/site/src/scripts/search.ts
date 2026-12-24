// The docs search dialog. Pagefind's own UI is not used: its markup and styles did not match the
// design, and this keeps every element built through the DOM (no HTML strings, CSP-safe).

interface SubResult {
  title: string;
  url: string;
  excerpt: string;
}
interface ResultData {
  url: string;
  meta: { title?: string };
  excerpt: string;
  sub_results?: SubResult[];
}
interface Pagefind {
  options(o: Record<string, unknown>): Promise<void>;
  init(): Promise<void>;
  debouncedSearch(q: string, o?: unknown, ms?: number): Promise<{ results: { data(): Promise<ResultData> }[] } | null>;
}

const MAX_PAGES = 12;
const MAX_SUBS = 3;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Pagefind excerpts are HTML-escaped text with <mark>; rebuild them as nodes. */
function excerpt(html: string): DocumentFragment {
  const out = document.createDocumentFragment();
  const doc = new DOMParser().parseFromString(`<p>${html}</p>`, 'text/html');
  for (const node of Array.from(doc.body.firstChild?.childNodes ?? [])) {
    if (node.nodeType === Node.TEXT_NODE) out.append(node.textContent ?? '');
    else if (node.nodeName === 'MARK') out.append(el('mark', undefined, node.textContent ?? ''));
    else out.append(node.textContent ?? '');
  }
  return out;
}

const pageIcon = () => {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 16 16');
  svg.setAttribute('class', 'm-ico');
  svg.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS(ns, 'path');
  p.setAttribute('d', 'M4 1.5 L10 1.5 L13 4.5 L13 14.5 L4 14.5 Z M10 1.5 L10 4.5 L13 4.5');
  svg.append(p);
  return svg;
};

class MSearch extends HTMLElement {
  private pagefind: Promise<Pagefind> | null = null;
  private section = '';
  private last: ResultData[] = [];
  private query = '';

  connectedCallback() {
    const base = this.dataset.base ?? '/';
    const open = this.querySelector<HTMLButtonElement>('[data-open]')!;
    const dialog = this.querySelector('dialog')!;
    const input = this.querySelector<HTMLInputElement>('[data-input]')!;
    const close = this.querySelector<HTMLButtonElement>('[data-close]')!;
    const shortcut = this.querySelector<HTMLElement>('[data-shortcut]')!;
    if (/(Mac|iPhone|iPod|iPad)/i.test(navigator.platform)) {
      shortcut.textContent = '⌘K';
      open.setAttribute('aria-keyshortcuts', 'Meta+K');
    }
    const show = () => {
      if (dialog.open) return;
      dialog.showModal();
      document.body.classList.add('m-search-locked');
      input.select();
      this.load(base);
    };
    const hide = () => {
      dialog.close();
    };
    dialog.addEventListener('close', () => document.body.classList.remove('m-search-locked'));
    open.addEventListener('click', show);
    close.addEventListener('click', hide);
    dialog.addEventListener('click', (e) => {
      if (e.target === dialog) hide();
      if ((e.target as Element).closest('a')) hide();
    });
    window.addEventListener('keydown', (e) => {
      const typing = e.target instanceof HTMLElement && (e.target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName));
      if ((e.key === 'k' || e.key === 'K') && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        if (dialog.open) hide();
        else show();
      } else if (e.key === '/' && !typing && !dialog.open) {
        e.preventDefault();
        show();
      }
    });
    input.addEventListener('input', () => this.run(base, input.value));
    input.addEventListener('keydown', (e) => {
      // Esc closes at once (a search field would first clear itself).
      if (e.key === 'Escape') {
        e.preventDefault();
        hide();
        return;
      }
      this.move(e);
    });
    this.querySelector('[data-results]')!.addEventListener('keydown', (e) => this.move(e as KeyboardEvent));
    for (const b of this.querySelectorAll<HTMLButtonElement>('[data-filters] button')) {
      b.addEventListener('click', () => {
        this.section = b.dataset.section ?? '';
        for (const o of this.querySelectorAll<HTMLButtonElement>('[data-filters] button')) o.setAttribute('aria-pressed', String(o === b));
        this.render(base);
      });
    }
  }

  private load(base: string): Promise<Pagefind> {
    if (!this.pagefind) {
      const url = `${base}pagefind/pagefind.js`;
      this.pagefind = (import(/* @vite-ignore */ url) as Promise<Pagefind>).then(async (pf) => {
        await pf.options({ excerptLength: 18 });
        await pf.init();
        return pf;
      });
      this.pagefind.catch(() => {
        this.message('Search is not available: the search index was not built.');
      });
    }
    return this.pagefind;
  }

  private async run(base: string, q: string) {
    this.query = q.trim();
    if (!this.query) {
      this.last = [];
      this.render(base);
      return;
    }
    const pf = await this.load(base);
    const search = await pf.debouncedSearch(this.query, {}, 150);
    if (search === null) return; // superseded by a newer query
    this.last = await Promise.all(search.results.slice(0, 40).map((r) => r.data()));
    this.render(base);
  }

  private message(text: string) {
    const empty = this.querySelector<HTMLElement>('[data-empty]')!;
    empty.textContent = text;
    empty.hidden = text === '';
  }

  private render(base: string) {
    const list = this.querySelector<HTMLUListElement>('[data-results]')!;
    const count = this.querySelector<HTMLElement>('[data-count]')!;
    list.replaceChildren();
    const pages = this.last.filter((r) => !this.section || r.url.startsWith(`${base}${this.section}/`));
    count.textContent = this.query ? `${pages.length} ${pages.length === 1 ? 'page' : 'pages'}` : '';
    this.message(this.query && pages.length === 0 ? `No results for “${this.query}”.` : '');
    pages.slice(0, MAX_PAGES).forEach((r, i) => {
      const li = el('li', 'm-search-result');
      const head = el('a', 'm-search-page');
      head.href = r.url;
      head.append(pageIcon(), el('span', 'm-search-title', r.meta.title ?? r.url), el('span', 'm-search-url', r.url));
      if (i === 0) head.append(el('span', 'm-search-dot'));
      li.append(head);
      const title = r.meta.title ?? '';
      const subs = (r.sub_results ?? []).filter((s) => s.url !== r.url && s.title !== title).slice(0, MAX_SUBS);
      if (subs.length === 0) {
        const p = el('span', 'm-search-excerpt');
        p.append(excerpt(r.excerpt));
        head.after(p);
      }
      for (const s of subs) {
        const a = el('a', 'm-search-sub');
        a.href = s.url;
        const text = el('span', 'm-search-excerpt');
        text.append(excerpt(s.excerpt));
        a.append(el('span', 'm-search-subtitle', s.title), text);
        li.append(a);
      }
      list.append(li);
    });
  }

  /** ↑ and ↓ move between the result links; from the input, ↓ enters the list. */
  private move(e: KeyboardEvent) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const links = Array.from(this.querySelectorAll<HTMLAnchorElement>('[data-results] a'));
    if (links.length === 0) return;
    e.preventDefault();
    const at = links.indexOf(document.activeElement as HTMLAnchorElement);
    const next = e.key === 'ArrowDown' ? Math.min(at + 1, links.length - 1) : at - 1;
    if (next < 0) this.querySelector<HTMLInputElement>('[data-input]')!.focus();
    else links[next].focus();
  }
}

customElements.define('m-search', MSearch);
