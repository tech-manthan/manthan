// The theme picker: System, Light or Dark for this browser, on the front page, every signed-out
// page and the console header. A small menu button; the choice applies at once.
import * as Menu from '@radix-ui/react-dropdown-menu';
import { Check, Monitor, Moon, Sun } from 'lucide-react';
import { useTheme } from '../lib/theme/provider';
import { parseChoice } from '../lib/theme/choice';
import type { Mode } from '../lib/theme/theme';

interface Option {
  value: Mode;
  label: string;
  Icon: typeof Sun;
}

const SYSTEM: Option = { value: 'system', label: 'System', Icon: Monitor };
const OPTIONS: Option[] = [
  SYSTEM,
  { value: 'light', label: 'Light', Icon: Sun },
  { value: 'dark', label: 'Dark', Icon: Moon },
];

export function ThemeMenu() {
  const { choice, serverMode, setChoice } = useTheme();
  const current = choice ?? serverMode;
  const shown = OPTIONS.find((o) => o.value === current) ?? SYSTEM;
  return (
    <Menu.Root modal={false}>
      <Menu.Trigger className="theme-btn" aria-label={`Theme: ${shown.label}`} title="Theme">
        <shown.Icon className="ico" aria-hidden="true" />
        <span className="theme-btn-l" aria-hidden="true">
          {shown.label}
        </span>
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content className="menu theme-menu" align="end" sideOffset={8}>
          <Menu.Label className="menu-label">Theme</Menu.Label>
          <Menu.RadioGroup
            value={current}
            onValueChange={(v) => {
              const m = parseChoice(v);
              if (m) setChoice(m);
            }}
          >
            {OPTIONS.map(({ value, label, Icon }) => (
              <Menu.RadioItem key={value} value={value} className="menu-item">
                <Icon className="ico" aria-hidden="true" />
                <span className="grow">{label}</span>
                <Menu.ItemIndicator>
                  <Check className="ico" aria-hidden="true" />
                </Menu.ItemIndicator>
              </Menu.RadioItem>
            ))}
          </Menu.RadioGroup>
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}
