// /admin/models/workers: the inference workers that registered with this server (GPU machines
// running vLLM, SGLang or llama-server). One card per worker: engine, address, models, state,
// load at the last heartbeat and when that was, and a Remove action. Refreshes every few seconds.
import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { Worker } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { DOCS } from '../../lib/docsLinks';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { LearnMore } from '../../components/DocsLink';
import { ModelsFrame } from '../../app/shell/Section';
import { PageLoading } from '../../app/shell/states';
import { ago } from '../keys/keyText';

/** How often the list is asked for again, in milliseconds. */
export const WORKERS_REFRESH_MS = 5000;

const ENGINES: Record<Worker['engine'], string> = { vllm: 'vLLM', sglang: 'SGLang', llama_server: 'llama-server' };

/** The state in words: what the router does with the worker. */
export function workerState(w: Worker): string {
  if (w.status === 'down') return 'Down';
  if (w.status === 'draining') return 'Finishing its requests';
  return w.routable ? 'Ready' : 'Not heard from';
}

function lampFor(w: Worker): 'live' | 'on' | 'off' | 'bad' {
  if (w.status === 'down' || (w.status === 'ready' && !w.routable)) return 'bad';
  if (w.status === 'draining') return 'off';
  return w.active > 0 ? 'live' : 'on';
}

/** KV cache use as a whole percentage, or a dash when the engine does not report it. */
export function kvText(usage: number | null): string {
  if (usage === null) return '–';
  return `${Math.round(Math.min(1, Math.max(0, usage)) * 100)}%`;
}

function WorkerCard({ w, now, onRemove }: { w: Worker; now: number; onRemove: () => void }) {
  return (
    <article className="card model" aria-labelledby={`w-${w.id}`} data-testid="worker-card">
      <div className="model-head">
        <div>
          <h3 id={`w-${w.id}`} className="mono">
            {w.name}
          </h3>
          <p className="lbl">
            {ENGINES[w.engine]}
            {w.version ? ` ${w.version}` : ''}
          </p>
        </div>
        <span className="chip">
          <Lamp state={lampFor(w)} small />
          {workerState(w)}
        </span>
      </div>
      <p className="model-state">
        Last heartbeat <span title={w.last_seen_at ? new Date(w.last_seen_at * 1000).toLocaleString() : undefined}>{ago(w.last_seen_at, now).toLowerCase()}</span>
      </p>
      <p className="lbl">
        <span className="mono worker-url">{w.base_url}</span>
      </p>
      <p className="lbl">
        {w.models.length ? (
          <>
            Serves <span className="mono">{w.models.join(', ')}</span>
          </>
        ) : (
          'Announces no models'
        )}
        {w.loras.length ? (
          <>
            {' '}
            · adapters <span className="mono">{w.loras.join(', ')}</span>
          </>
        ) : null}
      </p>
      <dl className="model-facts">
        <div>
          <dd className="mono">{num(w.active)}</dd>
          <dt>running</dt>
        </div>
        <div>
          <dd className="mono">{num(w.queued)}</dd>
          <dt>waiting</dt>
        </div>
        <div>
          <dd className="mono">{kvText(w.kv_cache_usage)}</dd>
          <dt>KV cache in use</dt>
        </div>
      </dl>
      <div className="model-foot">
        <span className="lbl">Registered {ago(w.registered_at, now).toLowerCase()}</span>
        <div className="acts">
          <Button size="sm" variant="ghost" onClick={onRemove} aria-label={`Remove ${w.name}`}>
            Remove
          </Button>
        </div>
      </div>
    </article>
  );
}

export function Workers() {
  const qc = useQueryClient();
  const workersQ = useQuery({ queryKey: qk.workers, queryFn: () => ep.workers(), refetchInterval: WORKERS_REFRESH_MS });
  const [removing, setRemoving] = useState<Worker | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const now = Math.floor(Date.now() / 1000);

  const remove = useMutation({
    mutationFn: (w: Worker) => ep.removeWorker(w.id),
    onMutate: () => {
      setErr(null);
      setInfo(null);
    },
    onSuccess: (_r, w) => {
      setInfo(`${w.name} was removed. It gets no requests until it registers again.`);
      setRemoving(null);
      void qc.invalidateQueries({ queryKey: qk.workers });
    },
    onError: (e) => setErr(errorText(e)),
  });

  const workers = [...(workersQ.data?.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const ready = workers.filter((w) => w.routable).length;

  return (
    <ModelsFrame sub={workersQ.data ? `${ready} of ${workers.length} worker${workers.length === 1 ? '' : 's'} taking requests.` : 'GPU machines that run models for this server.'}>
      <Notice kind="error">{err}</Notice>
      <Notice kind="success">{info}</Notice>
      {workersQ.isPending ? <PageLoading label="Loading the workers" /> : null}
      {workersQ.isError ? (
        <section className="state" aria-labelledby="wrk-err">
          <h2 id="wrk-err">The workers list did not load</h2>
          <p>{errorText(workersQ.error)}</p>
          <Button onClick={() => void workersQ.refetch()}>Try again</Button>
        </section>
      ) : null}
      {workersQ.data && workers.length === 0 ? (
        <section className="state" aria-labelledby="wrk-empty">
          <h2 id="wrk-empty">No workers yet</h2>
          <p>A worker is a machine with a graphics card that runs vLLM, SGLang or llama-server and registers itself here with a worker token. Its models then show up for everyone with access.</p>
          <div className="row-gap">
            <LearnMore to={DOCS.gpuWorker}>Set up a GPU worker</LearnMore>
          </div>
        </section>
      ) : null}
      {workers.length ? (
        <div className="model-grid">
          {workers.map((w) => (
            <WorkerCard key={w.id} w={w} now={now} onRemove={() => setRemoving(w)} />
          ))}
        </div>
      ) : null}

      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        title={removing ? `Remove ${removing.name}?` : 'Remove'}
        description="The server stops sending it requests and forgets it until it registers again with its worker token. To keep it away, stop it on its machine or take its token out of the server settings."
      >
        {removing ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={remove.isPending} onClick={() => remove.mutate(removing)}>
              Remove worker
            </Button>
          </div>
        ) : null}
      </Dialog>
    </ModelsFrame>
  );
}
