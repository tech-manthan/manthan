// The model picker: only the models the person's plan allows.
import { useEffect, useRef, useState } from 'react';
import { Check, ChevronDown } from 'lucide-react';
import { describeModel, useModels } from '../app/data';

export function ModelPicker({ value, onChange }: { value: string; onChange: (m: string) => void }) {
  const models = useModels();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent): void => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);
  const list = models.data ?? [];
  return (
    <div className="menu-wrap" ref={ref}>
      <button type="button" className="mpick" aria-haspopup="listbox" aria-expanded={open} aria-label={`Model: ${value || 'none'}`} onClick={() => setOpen((o) => !o)}>
        <span className="ellipsis">{value || (models.isLoading ? 'Loading models…' : 'No model')}</span>
        <ChevronDown size={14} className="mu" />
      </button>
      {open ? (
        <div className="pop" role="listbox" aria-label="Model" style={{ top: 'calc(100% + 6px)', left: 0, width: 'min(330px, 90vw)' }}>
          {list.map((m) => (
            <button
              type="button"
              key={m.id}
              role="option"
              aria-selected={m.id === value}
              className={m.id === value ? 'pi sel' : 'pi'}
              onClick={() => {
                onChange(m.id);
                setOpen(false);
              }}
            >
              <span className="col grow" style={{ lineHeight: 1.35 }}>
                <span className="mono" style={{ fontSize: 13 }}>
                  {m.id}
                  {m.manthan?.alias_of ? <span className="tg" style={{ marginLeft: 6 }}>{m.manthan.alias_of}</span> : null}
                </span>
                <span className="mu" style={{ fontSize: 12 }}>
                  {describeModel(m)}
                </span>
              </span>
              {m.id === value ? <Check size={15} /> : null}
            </button>
          ))}
          {list.length === 0 && !models.isLoading ? <p className="mu" style={{ padding: '8px 10px', margin: 0 }}>Your plan allows no chat models yet.</p> : null}
          <div className="note">Only the models your plan allows are listed. Your admin can add more.</div>
        </div>
      ) : null}
    </div>
  );
}
