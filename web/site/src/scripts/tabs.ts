// Code tabs and the Copy button (WAI-ARIA tabs pattern: arrow keys move between tabs). Without
// JavaScript the first panel shows and the others stay hidden; nothing else needs a script.

for (const box of document.querySelectorAll<HTMLElement>('[data-tabs]')) {
  const tabs = [...box.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  const panel = (tab: HTMLButtonElement) => document.getElementById(tab.getAttribute('aria-controls') ?? '');

  const select = (next: HTMLButtonElement, focus: boolean) => {
    for (const tab of tabs) {
      const on = tab === next;
      tab.setAttribute('aria-selected', String(on));
      tab.tabIndex = on ? 0 : -1;
      const p = panel(tab);
      if (p) p.hidden = !on;
    }
    if (focus) next.focus();
  };

  tabs.forEach((tab, i) => {
    tab.addEventListener('click', () => select(tab, false));
    tab.addEventListener('keydown', (e) => {
      const step = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
      if (e.key === 'Home') select(tabs[0], true);
      else if (e.key === 'End') select(tabs[tabs.length - 1], true);
      else if (step) select(tabs[(i + step + tabs.length) % tabs.length], true);
      else return;
      e.preventDefault();
    });
  });

  const copy = box.querySelector<HTMLButtonElement>('[data-copy]');
  if (copy) copy.hidden = false;
  copy?.addEventListener('click', async () => {
    const current = tabs.find((t) => t.getAttribute('aria-selected') === 'true');
    const text = current ? panel(current)?.textContent ?? '' : '';
    try {
      await navigator.clipboard.writeText(text);
      copy.textContent = 'Copied';
    } catch {
      copy.textContent = 'Copy failed';
    }
    setTimeout(() => (copy.textContent = 'Copy'), 1500);
  });
}
