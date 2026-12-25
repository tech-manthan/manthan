// /admin/settings/appearance: the theme editor (white-label, ADR-0019). Product name, logos, accent,
// light/dark/system, fonts, the sign-in headline and every colour of both schemes, each a runtime
// flag `ui.theme.*` saved through the admin flags API, with a live preview in both modes. Every
// draft goes through `parseTheme`, the same check a theme from the server gets, so the preview can
// never carry CSS or another origin. Below it, the front page's own settings.
import { useEffect, useMemo, useRef, useState, type ChangeEvent, type CSSProperties, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { FlagView, Json } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { base } from '../../lib/base';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { accentInk, contrast, isHex, parseHex } from '../../lib/theme/color';
import { useTheme } from '../../lib/theme/provider';
import { DEFAULT_THEME, parseTheme, safeAssetUrl, type FontSet, type Mode, type Palette, type Theme } from '../../lib/theme/theme';
import { FlagSetting, OVERRIDE_NOTE } from './FlagSetting';

/** Prefix of the theme flags. */
export const THEME_PREFIX = 'ui.theme.';
/** The palette fields, as in the flag keys `ui.theme.<scheme>.<field>`. */
export const PALETTE_FIELDS = ['bg', 'surface', 'fg', 'muted', 'line', 'field', 'plate', 'plate_fg', 'plate_muted', 'plate_line', 'ok', 'err', 'hl'] as const;
type PaletteField = (typeof PALETTE_FIELDS)[number];
const camel = (k: string): keyof Palette => k.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase()) as keyof Palette;

const PALETTE_NAMES: Record<PaletteField, string> = {
  bg: 'Page background',
  surface: 'Cards and fields',
  fg: 'Text and primary buttons',
  muted: 'Secondary text',
  line: 'Rules and borders',
  field: 'Field borders',
  plate: 'Readout panel',
  plate_fg: 'Text on the panel',
  plate_muted: 'Secondary text on the panel',
  plate_line: 'Rules on the panel',
  ok: 'Success text',
  err: 'Error text',
  hl: 'Code and highlights',
};

/** Longest logo the server stores: a data URL that fits the admin API's 64 KiB body limit. */
export const MAX_LOGO = 60_000;

const k = (field: string): string => `${THEME_PREFIX}${field}`;
type Draft = Record<string, string>;

/** The theme a draft would publish, in the server's snake_case form (`theme` in GET /auth/config). */
export function rawTheme(d: Draft) {
  const v = (f: string): string | undefined => d[k(f)]?.trim() || undefined;
  const pal = (s: string) => Object.fromEntries(PALETTE_FIELDS.map((f) => [f, v(`${s}.${f}`)]));
  return {
    product_name: v('product_name'),
    accent: v('accent'),
    mode: v('mode'),
    font: v('font'),
    sign_in_headline: v('sign_in_headline'),
    logo: { light: v('logo.light'), dark: v('logo.dark') },
    light: pal('light'),
    dark: pal('dark'),
  };
}

/** Why a draft value would be refused, or null. Mirrors the server's checks. */
export function problem(field: string, value: string): string | null {
  if (!value) return null;
  if (field === 'product_name' || field === 'sign_in_headline') {
    const max = field === 'product_name' ? 60 : 120;
    if (value.length > max) return `At most ${max} characters.`;
    if (!value.trim()) return 'Leave it empty for the default.';
    if (/[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/.test(value)) return 'One line, without control characters.';
    return null;
  }
  if (field.startsWith('logo.')) return value.length <= MAX_LOGO && safeAssetUrl(value) ? null : 'This logo cannot be used.';
  if (field === 'mode' || field === 'font') return null;
  return isHex(value) ? null : 'A colour code such as #FF5B1F or #F50.';
}

/** `#rgb` → `#rrggbb`, lower case, as `<input type="color">` needs. */
function full(hex: string): string {
  const rgb = parseHex(hex) ?? [0, 0, 0];
  return `#${rgb.map((c) => c.toString(16).padStart(2, '0')).join('')}`;
}

function vars(p: Palette, accent: string): CSSProperties {
  return {
    '--bg': p.bg, '--surface': p.surface, '--fg': p.fg, '--muted': p.muted, '--line': p.line, '--field': p.field, '--plate': p.plate,
    '--plate-fg': p.plateFg, '--plate-muted': p.plateMuted, '--plate-line': p.plateLine, '--ok': p.ok, '--err': p.err, '--hl': p.hl,
    '--accent': accent, '--accent-ink': accentInk(accent),
  } as CSSProperties;
}

function Preview({ theme, mode }: { theme: Theme; mode: 'light' | 'dark' }) {
  const pal = mode === 'dark' ? theme.dark : theme.light;
  const logo = mode === 'dark' ? theme.logo.dark ?? theme.logo.light : theme.logo.light ?? theme.logo.dark;
  return (
    <figure className={`preview ${theme.font === 'system' ? 'font-system' : ''}`} style={vars(pal, theme.accent)} data-testid={`preview-${mode}`}>
      <div className="pv-head">
        {logo ? <img src={logo} alt="" className="pv-logo" /> : <span className="pv-mark" aria-hidden="true" />}
        <strong>{theme.productName}</strong>
        <span className="pv-nav">Overview · Models · Usage</span>
      </div>
      <div className="pv-plate">
        <span className="pv-lamp" aria-hidden="true" />
        <span className="mono">model</span>
        <span className="pv-plate-muted">tokens/s</span>
        <span className="mono pv-big">38.4</span>
      </div>
      <p className="pv-headline">{theme.signInHeadline}</p>
      <div className="pv-card">
        <span className="pv-field">you@example.com</span>
        <span className="pv-status">
          <span className="pv-ok">Ready</span>
          <span className="pv-err">Stopped</span>
          <code className="pv-code">/v1</code>
        </span>
      </div>
      <div className="pv-btns">
        <span className="pv-btn primary">Add a model</span>
        <span className="pv-btn accent">Invite people</span>
      </div>
      <figcaption className="lbl">{mode === 'dark' ? 'Dark' : 'Light'}</figcaption>
    </figure>
  );
}

/** "Use the default" for one field, shown only while the field has a value of its own. */
function ResetButton({ show, what, onClick }: { show: boolean; what: string; onClick: () => void }) {
  if (!show) return null;
  return (
    <Button size="sm" variant="ghost" onClick={onClick} aria-label={`Use the default ${what.toLowerCase()}`}>
      Use the default
    </Button>
  );
}

function ColourInput({ id, label, value, fallback, error, onChange, hint }: { id: string; label: string; value: string; fallback: string; error: string | null; onChange: (v: string) => void; hint?: ReactNode }) {
  const shown = isHex(value) ? value : fallback;
  return (
    <div className="field-row colour-row">
      <label htmlFor={id}>{label}</label>
      <div className="row-gap">
        <input type="color" className="swatch" aria-label={`${label}: pick a colour`} value={full(shown)} onChange={(e) => onChange(e.target.value.toUpperCase())} />
        <Input
          id={id}
          className="mono w-code"
          value={value}
          placeholder={fallback}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => onChange(e.target.value.trim())}
          aria-invalid={error ? true : undefined}
          aria-describedby={[hint ? `${id}-hint` : '', error ? `${id}-err` : ''].filter(Boolean).join(' ') || undefined}
        />
        <ResetButton show={value !== ''} what={label} onClick={() => onChange('')} />
      </div>
      {hint ? (
        <p id={`${id}-hint`} className="hint">
          {hint}
        </p>
      ) : null}
      {error ? (
        <p id={`${id}-err`} className="hint error">
          {error}
        </p>
      ) : null}
    </div>
  );
}

function LogoInput({ which, value, fallbackText, onChange }: { which: 'light' | 'dark'; value: string; fallbackText: string; onChange: (v: string) => void }) {
  const [err, setErr] = useState<string | null>(null);
  const id = `ap-logo-${which}`;
  const label = which === 'light' ? 'Logo' : 'Logo on dark backgrounds';
  const safe = safeAssetUrl(value);

  function onFile(e: ChangeEvent<HTMLInputElement>): void {
    setErr(null);
    const input = e.target;
    const file = input.files?.[0];
    if (!file) return;
    if (!['image/png', 'image/svg+xml', 'image/webp'].includes(file.type)) {
      input.value = '';
      return setErr('Choose an SVG, PNG or WebP file.');
    }
    const r = new FileReader();
    r.onload = () => {
      input.value = '';
      const url = typeof r.result === 'string' ? r.result : '';
      if (url.length > MAX_LOGO) return setErr('The file is too large: keep it under about 44 kB. An SVG is usually much smaller.');
      if (!safeAssetUrl(url)) return setErr('This file cannot be used as a logo.');
      onChange(url);
    };
    r.readAsDataURL(file);
  }

  return (
    <div className="field-row">
      <label htmlFor={id}>{label}</label>
      <div className="row-gap logo-row">
        {safe ? <img src={safe} alt={which === 'light' ? 'Your logo' : 'Your logo for dark backgrounds'} className={`logo-thumb ${which === 'dark' ? 'on-dark' : ''}`} /> : <span className="lbl">{fallbackText}</span>}
        <input id={id} type="file" className="file-input" accept="image/svg+xml,image/png,image/webp" onChange={onFile} aria-describedby={`${id}-hint`} />
        <ResetButton show={value !== ''} what={label} onClick={() => onChange('')} />
      </div>
      <p id={`${id}-hint`} className="hint">
        {which === 'light' ? 'SVG, PNG or WebP, at least 64 px tall and under about 44 kB. It also becomes the tab icon.' : 'Only if the logo needs another version to stand out on dark backgrounds.'}
      </p>
      {err ? (
        <p className="hint error" role="alert">
          {err}
        </p>
      ) : null}
    </div>
  );
}

function Choices<T extends string>({ legend, name, value, options, onChange }: { legend: string; name: string; value: T; options: [T, string][]; onChange: (v: T) => void }) {
  return (
    <fieldset className="choices">
      <legend>{legend}</legend>
      {options.map(([v, l]) => (
        <label key={v} className="radio-row">
          <input type="radio" name={name} value={v} checked={value === v} onChange={() => onChange(v)} />
          <span>{l}</span>
        </label>
      ))}
    </fieldset>
  );
}

const valueOf = (f: FlagView | undefined): string => (typeof f?.value === 'string' ? f.value : '');
const defaultOf = (f: FlagView | undefined): string => (typeof f?.default === 'string' ? f.default : '');

/** Saves one flag so that it ends up at `value`: an override, or none when `value` is the default. */
async function saveFlag(flag: FlagView, value: string): Promise<FlagView> {
  if (value === defaultOf(flag) && flag.override) {
    const cleared = await ep.clearOverride(flag.key);
    // The config file may set something else; then the default needs an override of its own.
    if (cleared.value === value) return cleared;
  }
  return ep.setOverride(flag.key, value as Json, OVERRIDE_NOTE);
}

function ThemeEditor({ flags }: { flags: FlagView[] }) {
  const qc = useQueryClient();
  const { setPreview, previewing } = useTheme();
  const byKey = useMemo(() => new Map(flags.map((f) => [f.key, f])), [flags]);
  const saved = useMemo(() => Object.fromEntries(flags.map((f) => [f.key, valueOf(f)])) as Draft, [flags]);
  const [draft, setDraft] = useState<Draft>(saved);
  const [errs, setErrs] = useState<Record<string, string>>({});
  const [done, setDone] = useState(false);
  const last = useRef(saved);

  // New values from the server replace the fields that were not being edited.
  useEffect(() => {
    const before = last.current;
    last.current = saved;
    setDraft((d) => {
      const next = { ...d };
      for (const [key, v] of Object.entries(saved)) if (d[key] === undefined || d[key] === before[key]) next[key] = v;
      return next;
    });
  }, [saved]);

  const val = (field: string): string => draft[k(field)] ?? '';
  const has = (field: string): boolean => byKey.has(k(field));
  const set = (field: string, v: string): void => {
    setDone(false);
    setDraft((d) => ({ ...d, [k(field)]: v }));
  };
  const reset = (field: string): void => set(field, defaultOf(byKey.get(k(field))));
  const errorOf = (field: string): string | null => problem(field, val(field)) ?? errs[k(field)] ?? null;

  const theme = useMemo(() => parseTheme(rawTheme(draft)), [draft]);
  const dirty = flags.filter((f) => (draft[f.key] ?? '') !== valueOf(f)).map((f) => f.key);
  const invalid = dirty.filter((key) => problem(key.slice(THEME_PREFIX.length), draft[key] ?? ''));

  const save = useMutation({
    mutationFn: async (keys: string[]) => {
      const failed: Record<string, string> = {};
      for (const key of keys) {
        const flag = byKey.get(key);
        if (!flag) continue;
        try {
          await saveFlag(flag, draft[key] ?? '');
        } catch (e) {
          failed[key] = errorText(e);
        }
      }
      return failed;
    },
    onSuccess: (failed) => {
      setErrs(failed);
      setDone(Object.keys(failed).length === 0);
      setPreview(null);
      void qc.invalidateQueries({ queryKey: qk.flags });
      void qc.invalidateQueries({ queryKey: qk.authConfig });
    },
  });

  const accent = val('accent');
  const inkContrast = contrast(accentInk(theme.accent), '#FFFFFF');
  const failedCount = Object.keys(errs).length;
  const mode = (val('mode') || DEFAULT_THEME.mode) as Mode;
  const font = (val('font') || DEFAULT_THEME.font) as FontSet;

  return (
    <Sec title="Appearance" sub="Your name, logo and colours on every page, the sign-in page and the front page included. Leave a field empty to keep Manthan’s default.">
      <div className="appearance">
        <div className="form-grid one">
          {has('product_name') ? (
            <Field
              label="Product name"
              hint="Shown in the header, the tab title and on the sign-in page"
              id="ap-name"
              error={errorOf('product_name')}
              aside={<ResetButton show={val('product_name') !== ''} what="Product name" onClick={() => reset('product_name')} />}
            >
              {(p) => <Input {...p} value={val('product_name')} placeholder={DEFAULT_THEME.productName} maxLength={60} onChange={(e) => set('product_name', e.target.value)} />}
            </Field>
          ) : null}
          {has('logo.light') ? <LogoInput which="light" value={val('logo.light')} fallbackText="The Manthan mark" onChange={(v) => set('logo.light', v)} /> : null}
          {has('logo.dark') ? <LogoInput which="dark" value={val('logo.dark')} fallbackText="The same logo" onChange={(v) => set('logo.dark', v)} /> : null}
          {has('accent') ? (
            <ColourInput
              id="ap-accent"
              label="Accent colour"
              value={accent}
              fallback={DEFAULT_THEME.accent}
              error={errorOf('accent')}
              onChange={(v) => set('accent', v)}
              hint={
                <>
                  Used for lamps, charts and progress. Buttons with text on them use a darker shade ({accentInk(theme.accent)}, contrast {inkContrast.toFixed(1)}:1) so the text stays readable.
                </>
              }
            />
          ) : null}
          {has('mode') ? (
            <Choices<Mode>
              legend="Light or dark"
              name="ap-mode"
              value={mode}
              options={[
                ['light', 'Light'],
                ['dark', 'Dark'],
                ['system', 'Match each device'],
              ]}
              onChange={(v) => set('mode', v)}
            />
          ) : null}
          {has('font') ? (
            <Choices<FontSet>
              legend="Font"
              name="ap-font"
              value={font}
              options={[
                ['plex', 'IBM Plex Sans and Plex Mono'],
                ['system', 'The device’s own fonts'],
              ]}
              onChange={(v) => set('font', v)}
            />
          ) : null}
          {has('sign_in_headline') ? (
            <Field
              label="Sign-in page headline"
              id="ap-headline"
              error={errorOf('sign_in_headline')}
              aside={<ResetButton show={val('sign_in_headline') !== ''} what="Sign-in page headline" onClick={() => reset('sign_in_headline')} />}
            >
              {(p) => <Input {...p} value={val('sign_in_headline')} placeholder={DEFAULT_THEME.signInHeadline} maxLength={120} onChange={(e) => set('sign_in_headline', e.target.value)} />}
            </Field>
          ) : null}
          <details className="card filters-box palette-box">
            <summary>Every colour, for light and dark</summary>
            <div className="palette-cols">
              {(['light', 'dark'] as const).map((scheme) => (
                <fieldset key={scheme} className="choices palette">
                  <legend>{scheme === 'light' ? 'Light' : 'Dark'}</legend>
                  {PALETTE_FIELDS.filter((f) => has(`${scheme}.${f}`)).map((f) => (
                    <ColourInput
                      key={f}
                      id={`ap-${scheme}-${f}`}
                      label={PALETTE_NAMES[f]}
                      value={val(`${scheme}.${f}`)}
                      fallback={DEFAULT_THEME[scheme][camel(f)]}
                      error={errorOf(`${scheme}.${f}`)}
                      onChange={(v) => set(`${scheme}.${f}`, v)}
                    />
                  ))}
                </fieldset>
              ))}
            </div>
            <p className="lbl">Keep text readable: aim for a contrast of at least 4.5:1 between text and its background.</p>
          </details>
        </div>
        <div className="preview-col" aria-label="Live preview" role="group">
          <p className="lbl">Live preview</p>
          <Preview theme={theme} mode="light" />
          <Preview theme={theme} mode="dark" />
          <p className="lbl">“Match each device” follows each person’s own light or dark setting.</p>
        </div>
      </div>
      {failedCount ? <Notice kind="error">{failedCount === 1 ? 'One change was not saved; the field says why.' : `${failedCount} changes were not saved; the fields say why.`}</Notice> : null}
      {done && !dirty.length ? <Notice kind="success">Saved. Everyone sees the new look on their next page load.</Notice> : null}
      <div className="row-gap save-row">
        <Button variant="primary" disabled={!dirty.length || invalid.length > 0 || save.isPending} onClick={() => save.mutate(dirty)}>
          {save.isPending ? 'Saving…' : 'Save changes'}
        </Button>
        <Button
          variant="ghost"
          disabled={!dirty.length || save.isPending}
          onClick={() => {
            setDraft(saved);
            setErrs({});
          }}
        >
          Discard changes
        </Button>
        <Button
          variant="ghost"
          disabled={save.isPending}
          onClick={() => {
            setDone(false);
            setDraft(Object.fromEntries(flags.map((f) => [f.key, defaultOf(f)])));
          }}
        >
          Reset everything to Manthan’s look
        </Button>
        <Button variant="ghost" onClick={() => setPreview(theme)}>
          Try it in this tab
        </Button>
        {previewing ? (
          <Button variant="ghost" onClick={() => setPreview(null)}>
            Stop trying it
          </Button>
        ) : null}
        <span className="lbl" role="status">
          {dirty.length ? (dirty.length === 1 ? 'One unsaved change' : `${dirty.length} unsaved changes`) : 'No unsaved changes'}
        </span>
      </div>
    </Sec>
  );
}

export function Appearance() {
  const q = useQuery({ queryKey: [...qk.flags, 'prefix', THEME_PREFIX], queryFn: () => ep.flags(THEME_PREFIX) });
  const flags = q.data?.data.filter((f) => f.key.startsWith(THEME_PREFIX)) ?? [];
  return (
    <SettingsFrame>
      {q.isPending ? (
        <Sec title="Appearance">
          <p className="lbl" role="status">
            Loading…
          </p>
        </Sec>
      ) : q.isError ? (
        <Sec title="Appearance">
          <Notice kind="error">{errorText(q.error)}</Notice>
        </Sec>
      ) : flags.length ? (
        <ThemeEditor flags={flags} />
      ) : (
        <Sec title="Appearance">
          <Notice kind="info">This server has no theme settings yet. Update it to change the name, logo and colours here.</Notice>
        </Sec>
      )}
      <Sec
        title="Front page"
        sub="The public page people see at the server’s address before they sign in. It uses the name, logo and colours above."
        aside={
          <a className="link" href={`${base()}/welcome`} target="_blank" rel="noopener">
            Open the front page
          </a>
        }
      >
        <FlagSetting flagKey="ui.brand.description" label="Description" hint="One line under the name, such as what the server is for. Empty: no line." />
        <FlagSetting flagKey="ui.front_page.show_models" label="List the models" hint="Off: no model names are public." />
        <FlagSetting flagKey="ui.front_page.show_powered_by" label="Show “Runs on Manthan” in the footer" />
      </Sec>
    </SettingsFrame>
  );
}
