// Status messages. Errors are announced (role="alert"), the rest politely (role="status").
import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

export function Notice({ kind = 'info', children, className }: { kind?: 'info' | 'error' | 'success' | 'warning'; children: ReactNode; className?: string }) {
  if (children === null || children === undefined || children === false || children === '') return null;
  return (
    <div className={cn('notice', kind, className)} role={kind === 'error' ? 'alert' : 'status'}>
      <div className="notice-body">{children}</div>
    </div>
  );
}
