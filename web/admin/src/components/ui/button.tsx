// Button (shadcn/ui shape): variants map to plain CSS classes in index.css.
import { forwardRef, type ButtonHTMLAttributes } from 'react';
import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/cn';

export const buttonVariants = cva('btn', {
  variants: {
    variant: { default: '', primary: 'primary', ghost: 'ghost', danger: 'danger', accent: 'accent', icon: 'icon', onPlate: 'on-plate' },
    size: { default: '', sm: 'sm', lg: 'lg' },
    block: { true: 'block', false: '' },
  },
  defaultVariants: { variant: 'default', size: 'default', block: false },
});

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement>, VariantProps<typeof buttonVariants> {
  /** Render the child element (e.g. a router Link) with button styles. */
  asChild?: boolean;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { className, variant, size, block, asChild, type, ...props },
  ref,
) {
  const Comp = asChild ? Slot : 'button';
  return (
    <Comp
      ref={ref}
      className={cn(buttonVariants({ variant, size, block }), className)}
      {...(asChild ? {} : { type: type ?? 'button' })}
      {...props}
    />
  );
});
