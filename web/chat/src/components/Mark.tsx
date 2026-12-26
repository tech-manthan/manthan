// The logo: the approved mor pankh mark from assets/brand (copied to {base}/brand by
// scripts/copy-brand.mjs), or the white-label logo from the theme. Light and dark files are
// both present and CSS shows the one for the current mode (and the dark one on the plate).
import { base } from '../lib/base';
import { useTheme } from '../lib/theme/provider';

export function Mark({ size = 28, small }: { size?: number; small?: boolean }) {
  const { theme } = useTheme();
  const b = base();
  const light = theme.logo.light ?? `${b}/brand/${small ? 'mark-small.svg' : 'mark.svg'}`;
  const dark = theme.logo.dark ?? theme.logo.light ?? `${b}/brand/${small ? 'mark-small-on-dark.svg' : 'mark-on-dark.svg'}`;
  return (
    <>
      <img className="mark-light" src={light} width={size} height={size} alt="" />
      <img className="mark-dark" src={dark} width={size} height={size} alt="" />
    </>
  );
}

/** Logo and product name, as a home link or plain text. */
export function Brand({ name }: { name?: string }) {
  const { theme } = useTheme();
  return (
    <>
      <Mark />
      <span>{name ?? theme.productName}</span>
    </>
  );
}
