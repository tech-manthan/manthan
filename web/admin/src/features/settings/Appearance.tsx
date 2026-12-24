// /admin/settings/appearance: the theme editor (white-label, ADR-0019). Product name, logo, accent,
// light/dark/system, fonts and the sign-in headline, with a live preview in both modes. Every edit
// goes through `parseTheme`, the same check a server theme gets, so the preview can never carry
// CSS or another origin. Saving needs the server side of request 120 (`ui.theme.*` flags); until
// then the theme can be tried in this tab and copied as settings.
import { useMemo, useState, type ChangeEvent, type CSSProperties } from 'react';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { accentInk, contrast, isHex } from '../../lib/theme/color';
import { useTheme } from '../../lib/theme/provider';
import { DEFAULT_THEME, parseTheme, type FontSet, type Mode, type Palette, type Theme } from '../../lib/theme/theme';

/** The theme as the server would hold it (snake_case keys, as `ui.theme.*` in request 120). */
export function toRaw(t: Theme) {
  return {
    product_name: t.productName,
    logo: { light: t.logo.light, dark: t.logo.dark },
    accent: t.accent,
    mode: t.mode,
    font: t.font,
    sign_in_headline: t.signInHeadline,
    light: t.light,
    dark: t.dark,
  };
}

const MAX_LOGO = 200_000;

function vars(p: Palette, accent: string): CSSProperties {
  return {
    '--bg': p.bg, '--surface': p.surface, '--fg': p.fg, '--muted': p.muted, '--line': p.line, '--plate': p.plate, '--plate-fg': p.plateFg,
    '--plate-muted': p.plateMuted, '--accent': accent, '--accent-ink': accentInk(accent),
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
        <span className="mono pv-big">38.4</span>
      </div>
      <p className="pv-headline">{theme.signInHeadline}</p>
      <div className="pv-btns">
        <span className="pv-btn primary">Add a model</span>
        <span className="pv-btn accent">Invite people</span>
      </div>
      <figcaption className="lbl">{mode === 'dark' ? 'Dark' : 'Light'}</figcaption>
    </figure>
  );
}

export function Appearance() {
  const { theme: current, setPreview, previewing } = useTheme();
  const [draft, setDraft] = useState<Theme>(current);
  const [accentText, setAccentText] = useState(current.accent);
  const [logoErr, setLogoErr] = useState<string | null>(null);
  const safe = useMemo(() => parseTheme(toRaw(draft)), [draft]);
  const set = <K extends keyof Theme>(k: K, v: Theme[K]) => setDraft((d) => ({ ...d, [k]: v }));

  function onAccentText(v: string): void {
    setAccentText(v);
    if (isHex(v)) set('accent', v);
  }

  function onLogo(e: ChangeEvent<HTMLInputElement>): void {
    setLogoErr(null);
    const file = e.target.files?.[0];
    if (!file) return;
    if (!['image/png', 'image/svg+xml', 'image/webp'].includes(file.type)) return setLogoErr('Choose an SVG, PNG or WebP file.');
    const r = new FileReader();
    r.onload = () => {
      const url = typeof r.result === 'string' ? r.result : '';
      if (url.length > MAX_LOGO) return setLogoErr('The logo is too large; keep it under about 140 kB.');
      const checked = parseTheme({ logo: { light: url } }).logo.light;
      if (!checked) return setLogoErr('This file cannot be used as a logo.');
      setDraft((d) => ({ ...d, logo: { light: checked, dark: checked } }));
    };
    r.readAsDataURL(file);
  }

  const inkContrast = contrast(accentInk(safe.accent), '#FFFFFF');
  const json = JSON.stringify(toRaw(safe), null, 2);

  return (
    <SettingsFrame>
      <Sec title="Appearance" sub="Your name, logo and colours on every page, the sign-in page included.">
        <Notice kind="info">Saving needs a server update that is on its way. Until then you can try a look in this tab and copy it for the config file.</Notice>
        <div className="appearance">
          <div className="form-grid one">
            <Field label="Product name" hint="Shown in the header, the tab title and on the sign-in page" id="ap-name">
              {(p) => <Input {...p} value={draft.productName} maxLength={60} onChange={(e) => set('productName', e.target.value)} />}
            </Field>
            <div className="field-row">
              <label htmlFor="ap-logo">Logo</label>
              <div className="row-gap">
                {safe.logo.light ? <img src={safe.logo.light} alt="Your logo" className="logo-thumb" /> : <span className="lbl">The Manthan mark</span>}
                <input id="ap-logo" type="file" accept="image/svg+xml,image/png,image/webp" onChange={onLogo} aria-describedby="ap-logo-hint" />
                {safe.logo.light ? (
                  <Button size="sm" variant="ghost" onClick={() => set('logo', { light: null, dark: null })}>
                    Use the Manthan mark
                  </Button>
                ) : null}
              </div>
              <p id="ap-logo-hint" className="hint">
                SVG, PNG or WebP, at least 64 px tall. It also becomes the tab icon.
              </p>
              {logoErr ? (
                <p className="hint error" role="alert">
                  {logoErr}
                </p>
              ) : null}
            </div>
            <div className="field-row">
              <label htmlFor="ap-accent">Accent colour</label>
              <div className="row-gap">
                <input id="ap-accent" type="color" className="swatch" value={safe.accent.length === 7 ? safe.accent.toLowerCase() : '#ff5b1f'} onChange={(e) => onAccentText(e.target.value.toUpperCase())} />
                <Input
                  aria-label="Accent colour code"
                  className="mono w-code"
                  value={accentText}
                  onChange={(e) => onAccentText(e.target.value.trim())}
                  aria-invalid={isHex(accentText) ? undefined : true}
                  aria-describedby="ap-accent-hint"
                />
              </div>
              <p id="ap-accent-hint" className="hint">
                Used for lamps, charts and progress. Buttons with text on them use a darker shade ({accentInk(safe.accent)}, contrast {inkContrast.toFixed(1)}:1) so the text stays readable.
              </p>
            </div>
            <fieldset className="choices">
              <legend>Light or dark</legend>
              {(
                [
                  ['light', 'Light'],
                  ['dark', 'Dark'],
                  ['system', 'Match each device'],
                ] as [Mode, string][]
              ).map(([v, l]) => (
                <label key={v} className="radio-row">
                  <input type="radio" name="ap-mode" value={v} checked={draft.mode === v} onChange={() => set('mode', v)} />
                  <span>{l}</span>
                </label>
              ))}
            </fieldset>
            <fieldset className="choices">
              <legend>Font</legend>
              {(
                [
                  ['plex', 'IBM Plex Sans and Plex Mono'],
                  ['system', 'The device’s own fonts'],
                ] as [FontSet, string][]
              ).map(([v, l]) => (
                <label key={v} className="radio-row">
                  <input type="radio" name="ap-font" value={v} checked={draft.font === v} onChange={() => set('font', v)} />
                  <span>{l}</span>
                </label>
              ))}
            </fieldset>
            <Field label="Sign-in page headline" id="ap-headline">
              {(p) => <Input {...p} value={draft.signInHeadline} maxLength={120} onChange={(e) => set('signInHeadline', e.target.value)} />}
            </Field>
          </div>
          <div className="preview-col" aria-label="Live preview" role="group">
            <p className="lbl">Live preview</p>
            <Preview theme={safe} mode="light" />
            <Preview theme={safe} mode="dark" />
            <p className="lbl">“Match each device” follows each person’s own light or dark setting.</p>
          </div>
        </div>
        <div className="row-gap">
          <Button
            onClick={() => {
              setDraft({ ...DEFAULT_THEME, logo: { ...DEFAULT_THEME.logo }, light: { ...DEFAULT_THEME.light }, dark: { ...DEFAULT_THEME.dark } });
              setAccentText(DEFAULT_THEME.accent);
            }}
          >
            Reset to Manthan’s look
          </Button>
          <Button variant="ghost" onClick={() => setPreview(safe)}>
            Try it in this tab
          </Button>
          {previewing ? (
            <Button variant="ghost" onClick={() => setPreview(null)}>
              Stop trying it
            </Button>
          ) : null}
          <CopyButton value={json} label="Copy as settings" />
          <Button variant="primary" disabled aria-describedby="ap-save-why">
            Save
          </Button>
          <span id="ap-save-why" className="lbl">
            Saving needs the server change (request 120).
          </span>
        </div>
      </Sec>
    </SettingsFrame>
  );
}
