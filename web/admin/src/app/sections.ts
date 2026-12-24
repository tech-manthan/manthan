// The admin sections and their sub-pages, as on the design canvas. Pages that milestone 2
// builds render `ComingSoon` with this navigation, so every nav item already leads somewhere.
import type { SoonSection } from './shell/states';

const MODELS_TABS = { label: 'Models', items: [{ to: '/admin/models', label: 'On this server' }, { to: '/admin/models/catalog', label: 'Catalog' }] };
const PEOPLE_TABS = {
  label: 'People',
  items: [
    { to: '/admin/people', label: 'People' },
    { to: '/admin/people/invites', label: 'Invites and waitlist' },
    { to: '/admin/people/plans', label: 'Plans and quotas' },
  ],
};
export const SETTINGS_SIDE = {
  label: 'Settings sections',
  items: [
    { to: '/admin/settings', label: 'General' },
    { to: '/admin/settings/sign-in', label: 'Sign-in methods' },
    { to: '/admin/settings/email', label: 'Email' },
    { to: '/admin/settings/appearance', label: 'Appearance' },
    { to: '/admin/settings/flags', label: 'Feature flags', exact: false },
    { to: '/admin/settings/audit', label: 'Audit log' },
  ],
};

const SETTINGS = { title: 'Settings', sub: 'Every setting can also be set in the config file. Changes here take effect straight away.', side: SETTINGS_SIDE };

export const SOON: Record<string, { section: SoonSection; heading: string }> = {
  models: {
    heading: 'Models on this server',
    section: { title: 'Models', sub: 'What is installed, what is loaded, and how busy each model is.', tabs: MODELS_TABS, what: 'Load and unload models, turn them on or off, set aliases and add a model file that is already on this machine.' },
  },
  catalog: {
    heading: 'Model catalog',
    section: { title: 'Models', sub: 'Find a model, check it fits this machine, and install it.', tabs: MODELS_TABS, what: 'Search the catalog, see which files fit this machine’s memory, download them with progress, and import models from Ollama.' },
  },
  usage: {
    heading: 'Usage',
    section: { title: 'Usage', sub: 'Requests and tokens, by model and by person.', what: 'Totals for today, 7, 14 or 30 days, broken down by model and by person, with the list of recent requests.' },
  },
  people: {
    heading: 'People',
    section: { title: 'People', sub: 'Everyone who can use this server', tabs: PEOPLE_TABS, what: 'Everyone with an account, their plan and usage; invite people, change roles and plans, and open one person’s details.' },
  },
  invites: {
    heading: 'Invites and waitlist',
    section: { title: 'People', sub: 'Everyone who can use this server', tabs: PEOPLE_TABS, what: 'Create and revoke invite links, and approve or turn down people on the waitlist.' },
  },
  plans: {
    heading: 'Plans and quotas',
    section: { title: 'People', sub: 'Everyone who can use this server', tabs: PEOPLE_TABS, what: 'Plans set requests per minute, tokens per day, parallel streams and which models people may use.' },
  },
  general: { heading: 'General', section: { ...SETTINGS, what: 'The server’s name, address and maintenance mode.' } },
  signIn: { heading: 'Sign-in methods', section: { ...SETTINGS, what: 'Who can sign up (open, invite only, approval, closed), the waitlist, email verification and device sign-in for the command line.' } },
  email: { heading: 'Email', section: { ...SETTINGS, what: 'How this server sends sign-up, reset and invite emails, with a test message.' } },
  appearance: { heading: 'Appearance', section: { ...SETTINGS, what: 'Your logo, accent colour, light or dark, fonts and the sign-in headline, with a live preview.' } },
  flags: { heading: 'Feature flags', section: { ...SETTINGS, what: 'Every runtime setting with its value and where it comes from; set an override, add rules for roles, plans or people, and see the history.' } },
  audit: { heading: 'Audit log', section: { ...SETTINGS, what: 'Every sign-in, change and admin action, with filters and the details of each event.' } },
};
