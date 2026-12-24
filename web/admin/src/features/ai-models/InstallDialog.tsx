// The install form for a catalog file (row 83) or an Ollama model (row 88): the model's name and
// capabilities, and the licence, which must be accepted before anything downloads
// (`catalog_download_requires_license_acceptance`). API errors appear on the field they name.
import { useEffect, useState, type FormEvent } from 'react';
import { useMutation } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CatalogRepo, CatalogVariant, CuratedModel, Download, InstallFields, OllamaModel } from '../../lib/api/types';
import { bytes, disabledFlag, licenceText, megabytes, ollamaName, suggestName } from '../../lib/catalog';
import { errorText } from '../../lib/format';
import { CAPABILITIES, validModelName } from '../../lib/validate';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';

export type InstallTarget =
  | { kind: 'hf'; repo: CatalogRepo; variant: CatalogVariant; pick?: CuratedModel }
  | { kind: 'ollama'; model: OllamaModel };

interface Props {
  target: InstallTarget | null;
  onClose: () => void;
  onStarted: (job: Download, kind: 'hf' | 'ollama') => void;
  onFlagOff: (flag: string) => void;
}

export function InstallDialog({ target, onClose, onStarted, onFlagOff }: Props) {
  const [name, setName] = useState('');
  const [display, setDisplay] = useState('');
  const [caps, setCaps] = useState<string[]>(['chat', 'completions']);
  const [ctx, setCtx] = useState('8192');
  const [mmproj, setMmproj] = useState('');
  const [load, setLoad] = useState(false);
  const [accept, setAccept] = useState(false);
  const [err, setErr] = useState<[string | null, string] | null>(null);

  useEffect(() => {
    if (!target) return;
    setErr(null);
    setAccept(false);
    setLoad(false);
    setMmproj('');
    if (target.kind === 'hf') {
      setName(target.pick?.name ?? suggestName(target.variant.id));
      setDisplay(target.pick?.display_name ?? '');
      setCaps(target.pick ? [...target.pick.capabilities] : ['chat', 'completions']);
      setCtx(String(target.repo.ctx_size));
    } else {
      setName(suggestName(`${target.model.ollama_name}-${target.model.tag}`));
      setDisplay('');
      setCaps(['chat', 'completions']);
      setCtx('8192');
    }
  }, [target]);

  const go = useMutation({
    mutationFn: async (fields: InstallFields) => {
      if (!target) throw new Error('Nothing to install.');
      if (target.kind === 'hf') {
        return ep.startDownload({ ...fields, repo: target.repo.repo, revision: target.repo.sha, files: target.variant.files, ...(mmproj ? { mmproj } : {}) });
      }
      return ep.importOllama({ ...fields, ollama_name: ollamaName(target.model), tag: target.model.tag });
    },
    onSuccess: (job) => target && onStarted(job, target.kind),
    onError: (e) => {
      setErr([e instanceof ApiError ? e.param : null, errorText(e)]);
      const flag = disabledFlag(e);
      if (flag) onFlagOff(flag);
    },
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    const n = name.trim();
    const c = Number(ctx);
    if (!validModelName(n)) return setErr(['name', 'Names are 1–64 lowercase letters, digits, "-", "_" or ".".']);
    if (caps.length === 0) return setErr(['capabilities', 'Choose at least one capability.']);
    if (!Number.isInteger(c) || c < 256) return setErr(['ctx_size', 'The context size is at least 256 tokens.']);
    if (!accept) return setErr(['accept_license', 'Tick the box to accept the licence first.']);
    setErr(null);
    go.mutate({ name: n, ...(display.trim() ? { display_name: display.trim() } : {}), capabilities: caps, ctx_size: c, accept_license: true, load });
  }

  const licence =
    target?.kind === 'hf'
      ? licenceText(target.repo.license_name ?? target.repo.license)
      : licenceText(target?.model.license?.split('\n')[0]?.slice(0, 120));
  const errFor = (f: string) => (err && err[0] === f ? err[1] : null);
  const title = target?.kind === 'hf' ? `Install ${target.pick?.display_name ?? target.variant.id}` : target ? `Import ${ollamaName(target.model)}:${target.model.tag}` : 'Install';

  return (
    <Dialog open={target !== null} onClose={onClose} wide title={title}>
      {target ? (
        <form className="form-grid" onSubmit={submit} noValidate>
          <p className="lbl span-2">
            {target.kind === 'hf' ? (
              <>
                <span className="mono">{target.repo.repo}</span> · {target.variant.quantization ?? 'GGUF'} · {bytes(target.variant.size)} · needs about{' '}
                {megabytes(target.variant.memory_estimate_mb)} · {target.variant.fits ? 'fits in the memory budget' : 'over the memory budget: loading it unloads other models'}
              </>
            ) : (
              <>
                From the Ollama store on this machine · {bytes(target.model.size)} · nothing downloads
              </>
            )}
          </p>
          <Field label="Name" hint="What apps ask for" error={errFor('name')} id="in-name">
            {(p) => <Input {...p} className="mono" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} />}
          </Field>
          <Field label="Display name (optional)" id="in-display">
            {(p) => <Input {...p} value={display} onChange={(e) => setDisplay(e.target.value)} />}
          </Field>
          <Field label="Context size, tokens" error={errFor('ctx_size')} id="in-ctx">
            {(p) => <Input {...p} type="number" min={256} value={ctx} onChange={(e) => setCtx(e.target.value)} />}
          </Field>
          {target.kind === 'hf' && target.repo.mmproj.length ? (
            <Field label="Image projector (for pictures)" error={errFor('mmproj')} id="in-mmproj">
              {(p) => (
                <Select {...p} value={mmproj} onChange={(e) => setMmproj(e.target.value)}>
                  <option value="">None</option>
                  {target.repo.mmproj.map((m) => (
                    <option key={m.path} value={m.path}>
                      {m.path} ({bytes(m.size)})
                    </option>
                  ))}
                </Select>
              )}
            </Field>
          ) : null}
          <fieldset className="choices span-2">
            <legend>What it can do</legend>
            <div className="row-gap">
              {CAPABILITIES.map((c) => (
                <label key={c} className="check">
                  <input type="checkbox" value={c} checked={caps.includes(c)} onChange={(e) => setCaps(e.target.checked ? [...caps, c] : caps.filter((x) => x !== c))} />
                  <span>{c}</span>
                </label>
              ))}
            </div>
            {errFor('capabilities') ? <p className="hint error">{errFor('capabilities')}</p> : null}
          </fieldset>
          <label className="check span-2">
            <input type="checkbox" checked={load} onChange={(e) => setLoad(e.target.checked)} />
            <span>Load it when the install is done</span>
          </label>
          <div className="licence span-2">
            <p>
              Licence: <strong data-testid="licence">{licence}</strong>
            </p>
            <label className="check">
              <input id="in-accept" type="checkbox" checked={accept} onChange={(e) => setAccept(e.target.checked)} />
              <span>I have read the licence and accept it for this server</span>
            </label>
            {errFor('accept_license') ? <p className="hint error">{errFor('accept_license')}</p> : null}
          </div>
          {err ? (
            <p className="hint error span-2" role="alert">
              {err[1]}
            </p>
          ) : null}
          <div className="dlg-foot span-2">
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={!accept || go.isPending}>
              {target.kind === 'hf' ? 'Download and install' : 'Import'}
            </Button>
          </div>
        </form>
      ) : null}
    </Dialog>
  );
}
