// Dialog on the native <dialog> element (ADR-0019): showModal() gives the top layer, a focus
// trap, Escape to close and an inert background without injecting any <style> element, which
// the SPA CSP would block (Radix Dialog's scroll lock does that).
import { useEffect, useId, useRef, type ReactNode } from 'react';
import { X } from 'lucide-react';

interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  description?: ReactNode;
  children: ReactNode;
  /** Escape and the close button do nothing while true (e.g. a key shown once, not yet saved). */
  locked?: boolean;
  /** `drawer` slides in from the right edge (person details, event details). */
  variant?: 'dialog' | 'drawer';
  /** A wider dialog (install form, plan editor). */
  wide?: boolean;
}

export function Dialog({ open, onClose, title, description, children, locked, variant = 'dialog', wide }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId().replace(/:/g, '');

  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) {
      if (typeof d.showModal === 'function') d.showModal();
      else d.setAttribute('open', '');
    } else if (!open && d.open) {
      if (typeof d.close === 'function') d.close();
      else d.removeAttribute('open');
    }
  }, [open]);

  return (
    <dialog
      ref={ref}
      className={`dlg${variant === 'drawer' ? ' drawer' : ''}${wide ? ' wide' : ''}`}
      aria-labelledby={`${id}-t`}
      aria-describedby={description ? `${id}-d` : undefined}
      onCancel={(e) => {
        e.preventDefault();
        if (!locked) onClose();
      }}
    >
      {open ? (
        <div className="dlg-body">
          <div className="dlg-head">
            <div>
              <h2 id={`${id}-t`}>{title}</h2>
              {description ? <p id={`${id}-d`}>{description}</p> : null}
            </div>
            {locked ? null : (
              <button type="button" className="btn icon" onClick={onClose} aria-label="Close">
                <X className="ico" aria-hidden="true" />
              </button>
            )}
          </div>
          {children}
        </div>
      ) : null}
    </dialog>
  );
}
