import { describe, expect, it } from 'vitest';
import { DOCS, docsEnabled, docsForPath, flagDoc } from './docsLinks';

describe('docs links', () => {
  it('are same-origin paths under /docs/', () => {
    for (const to of Object.values(DOCS)) expect(to).toMatch(/^\/docs\//);
  });

  it('map console pages to their docs page', () => {
    expect(docsForPath('/admin')).toBe(DOCS.overview);
    expect(docsForPath('/admin/models/catalog')).toBe(DOCS.models);
    expect(docsForPath('/admin/people/invites')).toBe(DOCS.invites);
    expect(docsForPath('/admin/people/plans/')).toBe(DOCS.plans);
    expect(docsForPath('/admin/people')).toBe(DOCS.people);
    expect(docsForPath('/admin/settings/flags/auth.signup.mode')).toBe(DOCS.flags);
    expect(docsForPath('/admin/settings/audit')).toBe(DOCS.usage);
    expect(docsForPath('/keys')).toBe(DOCS.keys);
    expect(docsForPath('/admin/settings/appearance')).toBe(DOCS.appearance);
    expect(docsForPath('/admin/settings/general')).toBeNull();
    expect(docsForPath('/keysmith')).toBeNull();
  });

  it('link one flag to its reference entry', () => {
    expect(flagDoc('auth.signup.mode')).toBe('/docs/reference/flags/#auth.signup.mode');
  });

  it('are hidden only when the flag is off', () => {
    expect(docsEnabled(undefined)).toBe(true);
    expect(docsEnabled({})).toBe(true);
    expect(docsEnabled({ 'features.docs': true })).toBe(true);
    expect(docsEnabled({ 'features.docs': false })).toBe(false);
  });
});
