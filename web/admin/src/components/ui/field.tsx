// A labelled form field: label, control, hint and error wired with ids (aria-describedby,
// aria-invalid), so screen readers read the hint and the error with the control.
import { forwardRef, useId, type InputHTMLAttributes, type ReactNode, type SelectHTMLAttributes, type TextareaHTMLAttributes } from 'react';
import { cn } from '../../lib/cn';

export const Input = forwardRef<HTMLInputElement, InputHTMLAttributes<HTMLInputElement>>(function Input({ className, ...p }, ref) {
  return <input ref={ref} className={cn('input', className)} {...p} />;
});

export const Textarea = forwardRef<HTMLTextAreaElement, TextareaHTMLAttributes<HTMLTextAreaElement>>(function Textarea({ className, ...p }, ref) {
  return <textarea ref={ref} className={cn('input', className)} {...p} />;
});

export const Select = forwardRef<HTMLSelectElement, SelectHTMLAttributes<HTMLSelectElement>>(function Select({ className, ...p }, ref) {
  return <select ref={ref} className={cn('input', className)} {...p} />;
});

interface FieldProps {
  label: ReactNode;
  /** Shown to the right of the label (e.g. "Forgot it?"). */
  aside?: ReactNode;
  hint?: ReactNode;
  error?: string | null;
  id?: string;
  className?: string;
  children: (ids: { id: string; 'aria-describedby'?: string; 'aria-invalid'?: true }) => ReactNode;
}

export function Field({ label, aside, hint, error, id, className, children }: FieldProps) {
  const auto = useId();
  const fid = id ?? `f${auto.replace(/:/g, '')}`;
  const hintId = hint ? `${fid}-hint` : undefined;
  const errId = error ? `${fid}-err` : undefined;
  const describedBy = [hintId, errId].filter(Boolean).join(' ') || undefined;
  return (
    <div className={cn('field-row', className)}>
      {aside ? (
        <div className="label-row">
          <label htmlFor={fid}>{label}</label>
          {aside}
        </div>
      ) : (
        <label htmlFor={fid}>{label}</label>
      )}
      {children({ id: fid, 'aria-describedby': describedBy, ...(error ? { 'aria-invalid': true as const } : {}) })}
      {hint ? (
        <p id={hintId} className="hint">
          {hint}
        </p>
      ) : null}
      {error ? (
        <p id={errId} className="hint error">
          {error}
        </p>
      ) : null}
    </div>
  );
}
