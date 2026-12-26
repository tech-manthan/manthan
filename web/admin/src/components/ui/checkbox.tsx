// Checkbox and Switch on Radix primitives (keyboard and ARIA handled by Radix; no injected styles).
import * as CheckboxPrimitive from '@radix-ui/react-checkbox';
import * as SwitchPrimitive from '@radix-ui/react-switch';
import { Check } from 'lucide-react';
import type { ReactNode } from 'react';

interface CheckProps {
  checked: boolean;
  onCheckedChange: (on: boolean) => void;
  children: ReactNode;
  id?: string;
  disabled?: boolean;
}

/** A checkbox with its label as the clickable row. */
export function CheckRow({ checked, onCheckedChange, children, id, disabled }: CheckProps) {
  return (
    <label className="check">
      <CheckboxPrimitive.Root className="check-box" id={id} checked={checked} disabled={disabled} onCheckedChange={(v) => onCheckedChange(v === true)}>
        <CheckboxPrimitive.Indicator>
          <Check className="ico" size={14} aria-hidden="true" />
        </CheckboxPrimitive.Indicator>
      </CheckboxPrimitive.Root>
      <span>{children}</span>
    </label>
  );
}

export function Switch(props: { checked: boolean; onCheckedChange: (on: boolean) => void; 'aria-label'?: string; id?: string; disabled?: boolean }) {
  return (
    <SwitchPrimitive.Root className="switch" {...props}>
      <SwitchPrimitive.Thumb asChild>
        <span />
      </SwitchPrimitive.Thumb>
    </SwitchPrimitive.Root>
  );
}
