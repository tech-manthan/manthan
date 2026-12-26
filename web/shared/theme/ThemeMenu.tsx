// The theme picker: System, Light or Dark, on the front page, every signed-out page, the console
// header and the web chat. A small menu button; the choice applies at once. Built here, with no
// menu library, so both apps share it: it opens with a click, Enter, Space or the arrow keys,
// moves with the arrow keys, Home and End, and closes on Escape, Tab, a click outside or a choice.
import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';
import { Check, Monitor, Moon, Sun } from 'lucide-react';
import { useTheme } from './provider';
import type { Mode } from './theme';
import './theme-menu.css';

interface Option {
  value: Mode;
  label: string;
  Icon: typeof Sun;
}

const OPTIONS: Option[] = [
  { value: 'system', label: 'System', Icon: Monitor },
  { value: 'light', label: 'Light', Icon: Sun },
  { value: 'dark', label: 'Dark', Icon: Moon },
];

/** `align`: which edge of the button the menu lines up with; `side`: below or above it. */
export function ThemeMenu({ align = 'end', side = 'bottom' }: { align?: 'start' | 'end'; side?: 'top' | 'bottom' }) {
  const { choice, serverMode, setChoice } = useTheme();
  const current = choice ?? serverMode;
  const shown = OPTIONS.find((o) => o.value === current) ?? OPTIONS[0]!;
  const [open, setOpen] = useState(false);
  /** The item to focus when the menu opens: the current one, or the first or last. */
  const [start, setStart] = useState<'current' | 'first' | 'last'>('current');
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const items = useRef<(HTMLButtonElement | null)[]>([]);
  const id = useId();

  useEffect(() => {
    if (!open) return;
    const at = start === 'first' ? 0 : start === 'last' ? OPTIONS.length - 1 : Math.max(0, OPTIONS.findIndex((o) => o.value === current));
    items.current[at]?.focus();
    const onDown = (e: MouseEvent): void => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
    // Focus only when the menu opens, not when the choice changes inside it.
  }, [open]);

  const close = (refocus: boolean): void => {
    setOpen(false);
    if (refocus) button.current?.focus();
  };

  const onButtonKey = (e: KeyboardEvent<HTMLButtonElement>): void => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setStart(e.key === 'ArrowDown' ? 'first' : 'last');
      setOpen(true);
    }
  };

  const onMenuKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    const list = items.current.filter((x): x is HTMLButtonElement => x !== null);
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    const go = (i: number): void => list[(i + list.length) % list.length]?.focus();
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        go(at + 1);
        break;
      case 'ArrowUp':
        e.preventDefault();
        go(at - 1);
        break;
      case 'Home':
        e.preventDefault();
        go(0);
        break;
      case 'End':
        e.preventDefault();
        go(list.length - 1);
        break;
      case 'Escape':
        e.preventDefault();
        close(true);
        break;
      case 'Tab':
        close(false);
        break;
      default:
    }
  };

  return (
    <div className="theme-pick" ref={wrap}>
      <button
        ref={button}
        type="button"
        className="theme-btn"
        aria-label={`Theme: ${shown.label}`}
        title="Theme"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        data-state={open ? 'open' : 'closed'}
        onClick={() => {
          setStart('current');
          setOpen((o) => !o);
        }}
        onKeyDown={onButtonKey}
      >
        <shown.Icon size={16} aria-hidden="true" />
        <span className="theme-btn-l" aria-hidden="true">
          {shown.label}
        </span>
      </button>
      {open ? (
        <div className={`theme-menu theme-menu-${align} theme-menu-${side}`} role="menu" id={id} aria-label="Theme" onKeyDown={onMenuKey}>
          <div className="theme-menu-label" aria-hidden="true">
            Theme
          </div>
          {OPTIONS.map(({ value, label, Icon }, i) => (
            <button
              key={value}
              ref={(el) => {
                items.current[i] = el;
              }}
              type="button"
              role="menuitemradio"
              aria-checked={value === current}
              tabIndex={-1}
              className="theme-item"
              onClick={() => {
                setChoice(value);
                close(true);
              }}
            >
              <Icon size={16} aria-hidden="true" />
              <span className="theme-item-l">{label}</span>
              {value === current ? <Check size={16} aria-hidden="true" /> : null}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
