// The glowing "live" lamp. Decorative: the state is always also said in words next to it.
import { cn } from '../../lib/cn';

export function Lamp({ state = 'on', small }: { state?: 'on' | 'live' | 'off' | 'bad'; small?: boolean }) {
  return <span aria-hidden="true" className={cn('lamp', state === 'live' && 'live', state === 'off' && 'off', state === 'bad' && 'bad', small && 'sm')} />;
}
