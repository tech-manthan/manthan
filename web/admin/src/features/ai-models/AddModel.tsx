// "Add a model": registers a GGUF file that is already in the models directory. Only what
// the API accepts from the browser: no URL, no openai_compat backend, no extra_args (SSRF).
// The form checks names and paths first, the server checks them again.
import { useState, type FormEvent } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CreateModelRequest, LoadMode } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { CAPABILITIES, modelFormError, type ModelForm } from '../../lib/validate';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';

const EMPTY: ModelForm & { display_name: string; parallel: number | null; load_mode: LoadMode } = {
  name: '', display_name: '', backend: 'llama_server', capabilities: ['chat'], path: '', mmproj_path: '', sha256: '',
  ctx_size: 8192, parallel: 1, max_output_tokens: 2048, idle_unload: '10m', load_mode: 'on_demand',
};

const CAP_LABEL: Record<string, string> = {
  chat: 'Chat', completions: 'Completions', embeddings: 'Embeddings', tools: 'Tools', json_schema: 'JSON output', vision: 'Images', reasoning: 'Thinking',
};

export function AddModelDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const [f, setF] = useState(EMPTY);
  const [err, setErr] = useState<[string | null, string] | null>(null);
  const set = <K extends keyof typeof EMPTY>(k: K, v: (typeof EMPTY)[K]) => setF((o) => ({ ...o, [k]: v }));
  const numOrNull = (s: string) => (s.trim() === '' ? null : Number(s));

  const create = useMutation({
    mutationFn: (body: CreateModelRequest) => ep.createModel(body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.models });
      setF(EMPTY);
      onClose();
    },
    onError: (e) => setErr([e instanceof ApiError ? e.param : null, errorText(e)]),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    const problem = modelFormError(f);
    if (problem) {
      setErr(problem);
      return;
    }
    if (!f.parallel || f.parallel < 1) {
      setErr(['parallel', 'Parallel requests must be at least 1.']);
      return;
    }
    setErr(null);
    const body: CreateModelRequest = {
      name: f.name,
      backend: f.backend as CreateModelRequest['backend'],
      capabilities: f.capabilities,
      ...(f.display_name.trim() ? { display_name: f.display_name.trim() } : {}),
      ...(f.path ? { path: f.path } : {}),
      ...(f.mmproj_path ? { mmproj_path: f.mmproj_path } : {}),
      ...(f.sha256 ? { sha256: f.sha256.toLowerCase() } : {}),
      ctx_size: f.ctx_size ?? 0,
      parallel: f.parallel,
      max_output_tokens: f.max_output_tokens ?? 0,
      load_mode: f.load_mode,
      ...(f.idle_unload ? { idle_unload: f.idle_unload } : {}),
    };
    create.mutate(body);
  }

  const errFor = (field: string) => (err && err[0] === field ? err[1] : null);
  const general = err && !['name', 'backend', 'capabilities', 'path', 'mmproj_path', 'sha256', 'ctx_size', 'max_output_tokens', 'idle_unload', 'parallel'].includes(err[0] ?? '') ? err[1] : null;

  return (
    <Dialog open={open} onClose={onClose} wide title="Add a model" description="A GGUF file that is already in the models folder. To download one, use the catalog.">
      <form className="form-grid" onSubmit={submit} noValidate>
        <Field label="Name" hint="What apps ask for: lowercase letters, digits, - _ and ." error={errFor('name')} id="m-name">
          {(p) => <Input {...p} value={f.name} onChange={(e) => set('name', e.target.value)} autoComplete="off" spellCheck={false} />}
        </Field>
        <Field label="Display name (optional)" id="m-display">
          {(p) => <Input {...p} value={f.display_name} onChange={(e) => set('display_name', e.target.value)} />}
        </Field>
        <Field label="Runs on" error={errFor('backend')} id="m-backend" hint="Models on another server are set in the config file.">
          {(p) => (
            <Select {...p} value={f.backend} onChange={(e) => set('backend', e.target.value)}>
              <option value="llama_server">llama_server</option>
              <option value="mock">mock</option>
            </Select>
          )}
        </Field>
        <Field label="File" hint="Relative to the models folder, for example qwen/qwen3-4b-q4_k_m.gguf" error={errFor('path')} id="m-path">
          {(p) => <Input {...p} className="mono" value={f.path} onChange={(e) => set('path', e.target.value)} spellCheck={false} />}
        </Field>
        <fieldset className="choices span-2" aria-describedby={errFor('capabilities') ? 'm-caps-err' : undefined}>
          <legend>What it can do</legend>
          <div className="row-gap">
            {CAPABILITIES.map((c) => (
              <label key={c} className="check">
                <input
                  type="checkbox"
                  value={c}
                  checked={f.capabilities.includes(c)}
                  onChange={(e) => set('capabilities', e.target.checked ? [...f.capabilities, c] : f.capabilities.filter((x) => x !== c))}
                />
                <span>{CAP_LABEL[c] ?? c}</span>
              </label>
            ))}
          </div>
          {errFor('capabilities') ? (
            <p id="m-caps-err" className="hint error">
              {errFor('capabilities')}
            </p>
          ) : null}
        </fieldset>
        <Field label="Context size, tokens" error={errFor('ctx_size')} id="m-ctx">
          {(p) => <Input {...p} type="number" min={256} value={f.ctx_size ?? ''} onChange={(e) => set('ctx_size', numOrNull(e.target.value))} />}
        </Field>
        <Field label="Longest answer, tokens" error={errFor('max_output_tokens')} id="m-max">
          {(p) => <Input {...p} type="number" min={1} value={f.max_output_tokens ?? ''} onChange={(e) => set('max_output_tokens', numOrNull(e.target.value))} />}
        </Field>
        <Field label="Answers at once" error={errFor('parallel')} id="m-parallel">
          {(p) => <Input {...p} type="number" min={1} value={f.parallel ?? ''} onChange={(e) => set('parallel', numOrNull(e.target.value))} />}
        </Field>
        <Field label="When to load it" id="m-load">
          {(p) => (
            <Select {...p} value={f.load_mode} onChange={(e) => set('load_mode', e.target.value as LoadMode)}>
              <option value="on_demand">On the first request</option>
              <option value="always">At start, and keep it loaded</option>
            </Select>
          )}
        </Field>
        <Field label="Unload after idle for" hint="For example 10m or 1h" error={errFor('idle_unload')} id="m-idle">
          {(p) => <Input {...p} value={f.idle_unload} onChange={(e) => set('idle_unload', e.target.value)} />}
        </Field>
        <Field label="Image projector file (optional)" error={errFor('mmproj_path')} id="m-mmproj">
          {(p) => <Input {...p} className="mono" value={f.mmproj_path} onChange={(e) => set('mmproj_path', e.target.value)} spellCheck={false} />}
        </Field>
        <Field label="SHA-256 (optional)" hint="Checked when the model loads" error={errFor('sha256')} id="m-sha" className="span-2">
          {(p) => <Input {...p} className="mono" value={f.sha256} onChange={(e) => set('sha256', e.target.value)} spellCheck={false} />}
        </Field>
        {general ? (
          <p className="hint error span-2" role="alert">
            {general}
          </p>
        ) : err ? (
          <p className="sr-only" role="alert">
            {err[1]}
          </p>
        ) : null}
        <div className="dlg-foot span-2">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={create.isPending}>
            Add model
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
