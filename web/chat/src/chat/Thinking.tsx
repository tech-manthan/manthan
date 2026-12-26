// The model's thinking above its answer: live while it thinks, then folded into
// "Thought for N seconds", which opens to the full text.
import { useEffect, useId, useRef, useState } from 'react';
import { ChevronRight } from 'lucide-react';
import { thoughtLabel } from '../lib/thinking';

export function Thinking({ text, live, seconds }: { text: string; live: boolean; seconds: number }) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const id = useId();
  useEffect(() => {
    const el = box.current;
    if (live && el) el.scrollTop = el.scrollHeight;
  }, [live, text]);
  if (live) {
    return (
      <div className="think live" role="status" aria-live="polite">
        <div className="think-label shimmer">Thinking…</div>
        <div className="think-text" ref={box}>
          {text}
        </div>
      </div>
    );
  }
  return (
    <div className="think">
      <button type="button" className="think-toggle" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)}>
        <ChevronRight size={14} className="chev" aria-hidden="true" />
        {thoughtLabel(seconds)}
      </button>
      {open ? (
        <div className="think-text full" id={id}>
          {text}
        </div>
      ) : null}
    </div>
  );
}
