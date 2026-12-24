// /admin/models: the models on this server. Memory in use against the budget, one card per model
// (state in words, load/unload, on/off, keep loaded, remove), the model-unreachable state, aliases,
// and the "Add a model" form for a file already in the models directory.
// Not in the API yet (request 128): tokens a second, a restart action, default chat/embedding models.
import { useState } from 'react';
import { Link } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { AdminModel } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { megabytes } from '../../lib/catalog';
import { panelOrder, stateLabel } from '../../lib/live';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow, Switch } from '../../components/ui/checkbox';
import { Dialog } from '../../components/ui/dialog';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { ModelsFrame } from '../../app/shell/Section';
import { PageLoading } from '../../app/shell/states';
import { useFlag } from '../settings/FlagSetting';
import { AddModelDialog } from './AddModel';
import { Aliases } from './Aliases';
import { isLoaded, memoryUse, stateLine } from './modelText';

export const MEMORY_FLAG = 'models.memory_budget_mb';

function lampFor(m: AdminModel): 'live' | 'on' | 'off' | 'bad' {
  const s = m.runtime.state;
  if (s === 'error') return 'bad';
  if (s === 'loading' || s === 'unloading' || (s === 'ready' && m.runtime.slots_busy > 0)) return 'live';
  if (s === 'ready') return 'on';
  return 'off';
}

function MemoryPlate({ models, budgetMb }: { models: AdminModel[]; budgetMb: number | null }) {
  const use = memoryUse(models, budgetMb);
  const total = Math.max(budgetMb ?? use.usedMb, use.usedMb, 1);
  return (
    <section className="plate mem" aria-labelledby="mem-h">
      <div className="mem-head">
        <h2 id="mem-h">Memory</h2>
        <p>
          {budgetMb !== null ? (
            <>
              About <strong>{megabytes(use.usedMb)}</strong> of the {megabytes(budgetMb)} model budget in use
            </>
          ) : (
            <>About {megabytes(use.usedMb)} in use by loaded models</>
          )}
        </p>
      </div>
      <div className="mem-bar" aria-hidden="true">
        {use.segments
          .filter((s) => s.mb > 0)
          .map((s, i) => (
            <span key={s.name} className={`mem-seg s${i % 3}`} style={{ width: `${(100 * s.mb) / total}%` }} />
          ))}
      </div>
      <ul className="mem-legend">
        {use.segments.map((s, i) => (
          <li key={s.name}>
            <span className={`mem-dot s${i % 3}`} aria-hidden="true" />
            <span className="mono">{s.name}</span> {s.mb ? megabytes(s.mb) : 'size not known'}
          </li>
        ))}
        {use.freeMb !== null ? (
          <li>
            <span className="mem-dot free" aria-hidden="true" />
            Free {megabytes(use.freeMb)}
          </li>
        ) : null}
      </ul>
      <p className="lbl">Estimates from each model’s file and context size. Loading past the budget unloads the model used least recently.</p>
    </section>
  );
}

/** The model-unreachable state: what failed, and what to try. */
function Unreachable({ m, onLoad, busy }: { m: AdminModel; onLoad: () => void; busy: boolean }) {
  return (
    <section className="plate down" aria-labelledby={`down-${m.id}`} data-testid="model-down">
      <div className="row-gap">
        <Lamp state="bad" />
        <h2 id={`down-${m.id}`}>
          The server can’t reach <span className="mono">{m.name}</span>
        </h2>
      </div>
      {m.runtime.last_error ? <pre className="down-log mono">{m.runtime.last_error}</pre> : null}
      <p>Requests for this model fail until it loads again.</p>
      <ul className="down-fix">
        <li>Unload a model you are not using, then load this one again.</li>
        <li>Close other apps that use a lot of memory on this machine.</li>
        <li>
          Lower the context size or parallel requests in{' '}
          <Link to="/admin/settings/flags" className="link on-plate">
            feature flags
          </Link>
          .
        </li>
      </ul>
      <div className="row-gap">
        <Button variant="accent" onClick={onLoad} disabled={busy}>
          Load it again
        </Button>
      </div>
    </section>
  );
}

function ModelCard({ m, now, fits, onAct }: { m: AdminModel; now: number; fits: boolean | null; onAct: (a: Action) => void }) {
  const r = m.runtime;
  const loaded = isLoaded(m);
  const kept = m.effective.load_mode === 'always';
  return (
    <article className="card model" aria-labelledby={`m-${m.id}`} data-testid="model-card">
      <div className="model-head">
        <div>
          <h3 id={`m-${m.id}`} className="mono">
            {m.name}
          </h3>
          {m.display_name && m.display_name !== m.name ? <p className="lbl">{m.display_name}</p> : null}
        </div>
        <span className="chip">
          <Lamp state={lampFor(m)} small />
          {stateLabel(r.state)}
        </span>
      </div>
      <p className="model-state">
        {stateLine(m, now)}
        {!loaded && fits !== null ? (fits ? ' · fits in free memory' : ' · needs more free memory') : null}
      </p>
      {m.aliases.length ? (
        <p className="lbl">
          Also answers to <span className="mono">{m.aliases.join(', ')}</span>
        </p>
      ) : null}
      <dl className="model-facts">
        <div>
          <dd className="mono">{m.memory_estimate_mb ? megabytes(m.memory_estimate_mb) : '–'}</dd>
          <dt>{loaded ? 'memory' : 'when loaded'}</dt>
        </div>
        <div>
          <dd className="mono">{num(m.effective.max_context || m.ctx_size)}</dd>
          <dt>context, tokens</dt>
        </div>
        <div>
          <dd className="mono">{loaded ? `${r.slots_busy} / ${r.slots_total}` : '–'}</dd>
          <dt>streams busy</dt>
        </div>
        <div>
          <dd className="mono">{loaded ? num(r.queue_depth) : '–'}</dd>
          <dt>waiting</dt>
        </div>
      </dl>
      <div className="model-foot">
        <label className="row-gap lbl">
          <Switch checked={m.effective.enabled} onCheckedChange={(on) => onAct({ kind: 'enable', m, on })} aria-label={`Apps can use ${m.name}`} />
          {m.effective.enabled ? 'Apps can use it' : 'Turned off for apps'}
        </label>
        <div className="acts">
          {m.source === 'admin' ? (
            <Button size="sm" variant="ghost" onClick={() => onAct({ kind: 'remove', m })} aria-label={`Remove ${m.name}`}>
              Remove
            </Button>
          ) : null}
          {loaded ? (
            <>
              <Button size="sm" variant="ghost" onClick={() => onAct({ kind: 'keep', m, on: !kept })} aria-pressed={kept}>
                {kept ? 'Kept loaded' : 'Keep loaded'}
              </Button>
              <Button size="sm" onClick={() => onAct({ kind: 'unload', m })} disabled={r.state !== 'ready'} aria-label={`Unload ${m.name}`}>
                Unload
              </Button>
            </>
          ) : (
            <Button size="sm" variant="primary" onClick={() => onAct({ kind: 'load', m })} disabled={!m.effective.enabled} aria-label={`Load ${m.name}`}>
              Load
            </Button>
          )}
        </div>
      </div>
    </article>
  );
}

type Action =
  | { kind: 'load'; m: AdminModel }
  | { kind: 'unload'; m: AdminModel }
  | { kind: 'enable'; m: AdminModel; on: boolean }
  | { kind: 'keep'; m: AdminModel; on: boolean }
  | { kind: 'remove'; m: AdminModel };

export function Models() {
  const qc = useQueryClient();
  const modelsQ = useQuery({ queryKey: qk.models, queryFn: () => ep.models(), refetchInterval: 5000 });
  const budgetQ = useFlag(MEMORY_FLAG);
  const [adding, setAdding] = useState(false);
  const [unloading, setUnloading] = useState<AdminModel | null>(null);
  const [force, setForce] = useState(false);
  const [removing, setRemoving] = useState<AdminModel | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const now = Math.floor(Date.now() / 1000);

  const act = useMutation({
    mutationFn: async (a: Action) => {
      switch (a.kind) {
        case 'load': return ep.loadModel(a.m.id);
        case 'unload': return ep.unloadModel(a.m.id, force);
        case 'enable': return ep.updateModel(a.m.id, { enabled: a.on });
        case 'keep': return ep.updateModel(a.m.id, { load_mode: a.on ? 'always' : 'on_demand' });
        case 'remove': return ep.deleteModel(a.m.id);
      }
    },
    onMutate: () => {
      setErr(null);
      setInfo(null);
    },
    onSuccess: (_r, a) => {
      if (a.kind === 'load') setInfo(`${a.m.name} is loading.`);
      if (a.kind === 'remove') setInfo(`${a.m.name} was removed. Its file stays in the models folder.`);
      setUnloading(null);
      setRemoving(null);
      void qc.invalidateQueries({ queryKey: qk.models });
    },
    onError: (e) => setErr(errorText(e)),
  });

  const onAct = (a: Action) => {
    if (a.kind === 'unload') {
      setForce(false);
      setUnloading(a.m);
    } else if (a.kind === 'remove') setRemoving(a.m);
    else act.mutate(a);
  };

  const models = panelOrder(modelsQ.data?.data ?? []);
  const budget = typeof budgetQ.data?.value === 'number' ? budgetQ.data.value : null;
  const use = memoryUse(models, budget);
  const loadedN = models.filter(isLoaded).length;
  const down = models.filter((m) => m.runtime.state === 'error');

  const add = (
    <Button variant="primary" onClick={() => setAdding(true)}>
      <Plus className="ico" aria-hidden="true" />
      Add a model
    </Button>
  );

  return (
    <ModelsFrame sub={modelsQ.data ? `${loadedN} loaded and ${models.length} installed.` : 'What is installed, what is loaded, and how busy each model is.'} actions={add}>
      <Notice kind="error">{err}</Notice>
      <Notice kind="success">{info}</Notice>
      {modelsQ.isPending ? <PageLoading label="Loading the models" /> : null}
      {modelsQ.isError ? (
        <section className="state" aria-labelledby="mod-err">
          <h2 id="mod-err">The models list did not load</h2>
          <p>{errorText(modelsQ.error)}</p>
          <Button onClick={() => void modelsQ.refetch()}>Try again</Button>
        </section>
      ) : null}
      {modelsQ.data && models.length === 0 ? (
        <section className="state" aria-labelledby="mod-empty">
          <h2 id="mod-empty">No models yet</h2>
          <p>Install one from the catalog, or add a model file that is already in the models folder.</p>
          <div className="row-gap">
            <Link to="/admin/models/catalog" className="btn primary">
              Open the catalog
            </Link>
            <Button onClick={() => setAdding(true)}>Add a model file</Button>
          </div>
        </section>
      ) : null}
      {down.map((m) => (
        <Unreachable key={m.id} m={m} busy={act.isPending} onLoad={() => act.mutate({ kind: 'load', m })} />
      ))}
      {models.length ? (
        <>
          <MemoryPlate models={models} budgetMb={budget} />
          <div className="model-grid">
            {models.map((m) => (
              <ModelCard key={m.id} m={m} now={now} fits={use.fits(m)} onAct={onAct} />
            ))}
          </div>
          <Aliases models={models} />
        </>
      ) : null}

      <AddModelDialog open={adding} onClose={() => setAdding(false)} />
      <Dialog
        open={unloading !== null}
        onClose={() => setUnloading(null)}
        title={unloading ? `Unload ${unloading.name}?` : 'Unload'}
        description="It loads again on the next request that asks for it, unless it is turned off."
      >
        {unloading ? (
          <>
            {unloading.runtime.slots_busy > 0 ? (
              <CheckRow checked={force} onCheckedChange={setForce}>
                Stop the {unloading.runtime.slots_busy} answer{unloading.runtime.slots_busy === 1 ? '' : 's'} in progress now (otherwise it waits for them)
              </CheckRow>
            ) : null}
            <div className="dlg-foot">
              <Button variant="ghost" onClick={() => setUnloading(null)}>
                Cancel
              </Button>
              <Button variant="primary" disabled={act.isPending} onClick={() => act.mutate({ kind: 'unload', m: unloading })}>
                Unload
              </Button>
            </div>
          </>
        ) : null}
      </Dialog>
      <Dialog open={removing !== null} onClose={() => setRemoving(null)} title={removing ? `Remove ${removing.name}?` : 'Remove'} description="It is unloaded and taken off this server. The file stays in the models folder.">
        {removing ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={act.isPending} onClick={() => act.mutate({ kind: 'remove', m: removing })}>
              Remove model
            </Button>
          </div>
        ) : null}
      </Dialog>
    </ModelsFrame>
  );
}
