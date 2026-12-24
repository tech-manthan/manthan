// Copies a value to the clipboard (Clipboard API only) and says whether it worked.
import { useState } from 'react';
import { Copy } from 'lucide-react';
import { Button, type ButtonProps } from './button';

export function CopyButton({ value, label = 'Copy', iconOnly, ...rest }: { value: string; label?: string; iconOnly?: boolean } & Omit<ButtonProps, 'value'>) {
  const [done, setDone] = useState<string | null>(null);
  async function copy(): Promise<void> {
    try {
      await navigator.clipboard.writeText(value);
      setDone('Copied');
    } catch {
      setDone('Copy failed: select the text and copy it yourself');
    }
  }
  return (
    <>
      <Button size="sm" variant="ghost" onClick={copy} aria-label={iconOnly ? label : undefined} {...rest}>
        {iconOnly ? <Copy className="ico" aria-hidden="true" /> : label}
      </Button>
      <span className="sr-only" role="status">
        {done ?? ''}
      </span>
      {done && !iconOnly ? <span className="lbl" aria-hidden="true">{done}</span> : null}
    </>
  );
}
