// Joins class names (shadcn's `cn`, without Tailwind's merge step: plain CSS classes here).
import { clsx, type ClassValue } from 'clsx';

export function cn(...inputs: ClassValue[]): string {
  return clsx(inputs);
}
