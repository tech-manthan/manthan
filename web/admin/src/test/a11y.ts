// A small axe-style check for screen tests: every form control, button and link has an
// accessible name, images have alt text, and ids are unique. It looks at what is rendered, so
// call it once the page has its data.
import { expect } from 'vitest';

function hidden(el: Element): boolean {
  return !!el.closest('[aria-hidden="true"], [hidden]') || (el instanceof HTMLInputElement && el.type === 'hidden');
}

function nameOf(el: Element, doc: Document): string {
  const label = el.getAttribute('aria-label');
  if (label?.trim()) return label;
  const by = el.getAttribute('aria-labelledby');
  if (by) {
    const t = by.split(/\s+/).map((id) => doc.getElementById(id)?.textContent ?? '').join(' ').trim();
    if (t) return t;
  }
  if (el.id) {
    const l = doc.querySelector(`label[for="${CSS.escape(el.id)}"]`);
    if (l?.textContent?.trim()) return l.textContent;
  }
  const wrap = el.closest('label');
  if (wrap?.textContent?.trim()) return wrap.textContent;
  if (el.closest('fieldset')?.querySelector('legend') && (el as HTMLInputElement).type === 'radio') {
    const l = el.closest('label');
    if (l?.textContent?.trim()) return l.textContent;
  }
  if (el.tagName === 'BUTTON' || el.tagName === 'A' || el.getAttribute('role') === 'button') return (el.textContent ?? '').trim();
  return el.getAttribute('title') ?? '';
}

/** Problems found under `root`, as readable lines (empty when all is well). */
export function a11yProblems(root: ParentNode = document.body, doc: Document = document): string[] {
  const out: string[] = [];
  const describe = (el: Element) => `<${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ''}${el.getAttribute('type') ? ` type=${el.getAttribute('type')}` : ''}> ${el.outerHTML.slice(0, 80)}`;
  for (const el of root.querySelectorAll('input, select, textarea, button, a[href], [role="switch"], [role="checkbox"], [role="tab"]')) {
    if (hidden(el)) continue;
    if (!nameOf(el, doc).trim()) out.push(`no accessible name: ${describe(el)}`);
  }
  for (const img of root.querySelectorAll('img')) if (!hidden(img) && !img.hasAttribute('alt')) out.push(`image without alt: ${describe(img)}`);
  const seen = new Map<string, number>();
  for (const el of root.querySelectorAll('[id]')) seen.set(el.id, (seen.get(el.id) ?? 0) + 1);
  for (const [id, n] of seen) if (n > 1) out.push(`duplicate id "${id}" (${n} times)`);
  for (const t of root.querySelectorAll('table')) if (!t.querySelector('caption') && !t.getAttribute('aria-label') && !t.getAttribute('aria-labelledby')) out.push(`table without a caption: ${describe(t)}`);
  return out;
}

export function expectAccessible(root: ParentNode = document.body): void {
  expect(a11yProblems(root)).toEqual([]);
}
