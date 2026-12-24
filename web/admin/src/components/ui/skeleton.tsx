import { cn } from '../../lib/cn';

/** A loading placeholder bar; give it a width class or wrap it. Hidden from screen readers. */
export function Skeleton({ className }: { className?: string }) {
  return <span aria-hidden="true" className={cn('sk', className)} />;
}
