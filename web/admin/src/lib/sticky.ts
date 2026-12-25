// Pinned page chrome. The header and the page title stay on screen while the page scrolls under
// them; the section list and table headings are pinned just below. Their offsets depend on how
// tall the header and title really are (they wrap on narrow screens), so each one publishes its
// height as a CSS variable on the root element, and the stylesheet reads it.
import { useEffect, useRef } from 'react';

/** Keeps `--<name>` on <html> equal to the element's height; resets it to 0 on unmount. */
export function useHeightVar<T extends HTMLElement>(name: string) {
  const ref = useRef<T>(null);
  useEffect(() => {
    const el = ref.current;
    const root = document.documentElement;
    if (!el) return undefined;
    const set = () => root.style.setProperty(`--${name}`, `${el.getBoundingClientRect().height}px`);
    set();
    if (typeof ResizeObserver === 'undefined') return () => root.style.setProperty(`--${name}`, '0px');
    const ro = new ResizeObserver(set);
    ro.observe(el);
    return () => {
      ro.disconnect();
      root.style.setProperty(`--${name}`, '0px');
    };
  }, [name]);
  return ref;
}

/** Sets `data-scrolled` on <html> once the page has moved, so pinned bars can show a divider. */
export function useScrolledFlag() {
  useEffect(() => {
    const root = document.documentElement;
    const on = () => {
      if (window.scrollY > 0) root.setAttribute('data-scrolled', '');
      else root.removeAttribute('data-scrolled');
    };
    on();
    window.addEventListener('scroll', on, { passive: true });
    return () => {
      window.removeEventListener('scroll', on);
      root.removeAttribute('data-scrolled');
    };
  }, []);
}
