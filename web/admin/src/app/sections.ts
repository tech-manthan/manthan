// The admin sections and their sub-pages, as on the design canvas: tabs inside Models and People,
// a side navigation inside Settings.
import type { TabLink } from './shell/PageHead';

export const MODELS_TABS: TabLink[] = [
  { to: '/admin/models', label: 'On this server' },
  { to: '/admin/models/catalog', label: 'Catalog' },
  { to: '/admin/models/workers', label: 'Workers' },
];

export const PEOPLE_TABS: TabLink[] = [
  { to: '/admin/people', label: 'People' },
  { to: '/admin/people/invites', label: 'Invites and waitlist' },
  { to: '/admin/people/plans', label: 'Plans and quotas' },
  { to: '/admin/people/reports', label: 'Reports' },
];

export const SETTINGS_SIDE: TabLink[] = [
  { to: '/admin/settings', label: 'General' },
  { to: '/admin/settings/sign-in', label: 'Sign-in methods' },
  { to: '/admin/settings/email', label: 'Email' },
  { to: '/admin/settings/appearance', label: 'Appearance' },
  { to: '/admin/settings/web-chat', label: 'Web chat' },
  { to: '/admin/settings/connectors', label: 'Connectors' },
  { to: '/admin/settings/flags', label: 'Feature flags', exact: false },
  { to: '/admin/settings/audit', label: 'Audit log' },
];
