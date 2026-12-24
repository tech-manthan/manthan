// /admin/models/catalog: find a model, check it fits this machine, and install it (api.md § Model
// catalog, rows 80–88). Picked-for-you list, Hugging Face search, a repo's files with the fit check,
// downloads with progress (polled only while a job moves and the tab is visible), and Ollama import.
// Each half is behind its flag; when one is off the page names the flag instead of an error.
import { useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep, validRepo } from '../../lib/api/endpoints';
import type { CatalogRepo, CatalogVariant, CuratedModel, Download, OllamaModel } from '../../lib/api/types';
import {
  FLAG_CATALOG, FLAG_OLLAMA, bytes, disabledFlag, gatedLabel, isActive, licenceText, megabytes, ollamaName, percent, statusLabel,
} from '../../lib/catalog';
import { errorText, num } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../../components/ui/tabs';
import { ModelsFrame, Sec } from '../../app/shell/Section';
import { InstallDialog, type InstallTarget } from './InstallDialog';

const AFTER = 'The model appears on the Models page once its download completes.';

function FlagOff({ flag, what }: { flag: string; what: string }) {
  return (
    <div className="notice" role="status" data-testid="flag-off">
      <div className="notice-body">
        {what} is turned off on this server. Turn on{' '}
        <Link to="/admin/settings/flags/$key" params={{ key: flag }} className="mono link">
          {flag}
        </Link>{' '}
        to use it.
      </div>
    </div>
  );
}

type StepState = 'done' | 'now' | 'wait' | 'bad';

function steps(d: Download): { title: string; detail: string; state: StepState }[] {
  const order = ['running', 'verifying', 'registering'];
  const at = d.status === 'done' ? 3 : d.status === 'queued' ? 0 : Math.max(0, order.indexOf(d.status));
  const bad = d.status === 'failed' || d.status === 'cancelled';
  const s = (i: number): StepState => (bad && i === at ? 'bad' : i < at ? 'done' : i === at && !bad && d.status !== 'queued' ? 'now' : 'wait');
  return [
    { title: d.source === 'ollama' ? 'Copy the file' : 'Download', detail: `${bytes(d.bytes_done)} of ${bytes(d.bytes_total)}`, state: s(0) },
    { title: 'Check the file', detail: 'Compares its checksum with the source', state: s(1) },
    { title: 'Add it to this server', detail: d.load ? 'Registers and loads it' : 'Registers it as a model', state: s(2) },
  ];
}

function DownloadRow({ d, onCancel, busy }: { d: Download; onCancel: () => void; busy: boolean }) {
  const p = percent(d);
  const live = isActive(d);
  return (
    <li className="dl" data-testid="download">
      <div className="dl-head">
        <div>
          <span className="mono dl-name">{d.model_name}</span>
          <span className="lbl"> {d.source === 'ollama' ? 'from Ollama' : d.repo}</span>
        </div>
        <span className="chip">
          <Lamp state={live ? 'live' : d.status === 'failed' ? 'bad' : d.status === 'done' ? 'on' : 'off'} small />
          {statusLabel(d.status)}
        </span>
      </div>
      {live || d.status === 'done' ? (
        <div className="dl-progress">
          <progress value={p} max={100} aria-label={`${d.model_name}: ${p}% downloaded`} />
          <span className="mono lbl">{p}%</span>
        </div>
      ) : null}
      <ol className="steps dl-steps">
        {steps(d).map((s, i) => (
          <li key={s.title} className={s.state === 'done' ? 'done' : undefined}>
            <span className="n mono">{i + 1}</span>
            <span className="what">
              {s.title}
              <span className="lbl"> {s.detail}</span>
            </span>
            <span className="end">{s.state === 'done' ? 'Done' : s.state === 'now' ? 'Now' : s.state === 'bad' ? statusLabel(d.status) : 'Waiting'}</span>
          </li>
        ))}
      </ol>
      {d.error ? <p className="hint error">{d.error.message}</p> : null}
      {d.license_accepted && d.license ? <p className="lbl">Licence accepted: {licenceText(d.license.split('\n')[0]?.slice(0, 120))}</p> : null}
      {live ? (
        <div className="row-gap">
          <Button size="sm" variant="ghost" onClick={onCancel} disabled={busy} aria-label={`Cancel download ${d.model_name}`}>
            Cancel install
          </Button>
        </div>
      ) : null}
    </li>
  );
}

function RepoSheet({ repo, onInstall }: { repo: CatalogRepo; onInstall: (v: CatalogVariant) => void }) {
  const gated = gatedLabel(repo.gated);
  return (
    <Sec title={<span className="mono">{repo.repo}</span>} sub={`Files that run here, with the memory each needs at a ${num(repo.ctx_size)}-token context.`} id="repo">
      <dl className="facts">
        <dt>Licence</dt>
        <dd>{licenceText(repo.license_name ?? repo.license)}</dd>
        <dt>Memory budget</dt>
        <dd>{megabytes(repo.memory_budget_mb)}</dd>
        <dt>Revision</dt>
        <dd className="mono">{repo.sha.slice(0, 12)}</dd>
        {gated ? (
          <>
            <dt>Access</dt>
            <dd>{gated}</dd>
          </>
        ) : null}
      </dl>
      {repo.variants.length === 0 ? (
        <p className="lbl">This repo has no GGUF files this server can run.</p>
      ) : (
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Files in {repo.repo}</caption>
            <thead>
              <tr>
                <th scope="col">File</th>
                <th scope="col">Build</th>
                <th scope="col">Size</th>
                <th scope="col">Needs</th>
                <th scope="col">This machine</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {repo.variants.map((v) => (
                <tr key={v.id}>
                  <td className="mono">
                    {v.id}
                    {v.shards > 1 ? <span className="lbl"> · {v.shards} parts{v.complete ? '' : ', some missing'}</span> : null}
                  </td>
                  <td className="mono">{v.quantization ?? '–'}</td>
                  <td className="mono">{bytes(v.size)}</td>
                  <td className="mono">{megabytes(v.memory_estimate_mb)}</td>
                  <td className={v.fits ? 'ok' : 'bad'}>{v.fits ? 'Fits' : 'Over budget'}</td>
                  <td className="actions">
                    <Button size="sm" variant={v.fits ? 'primary' : 'default'} disabled={!v.complete} onClick={() => onInstall(v)} aria-label={`Install ${v.id}`}>
                      Install
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {repo.mmproj.length ? <p className="lbl">{repo.mmproj.length} image projector file(s) available; choose one when installing.</p> : null}
    </Sec>
  );
}

export function Catalog() {
  const qc = useQueryClient();
  const [info, setInfo] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [searched, setSearched] = useState('');
  const [repoInput, setRepoInput] = useState('');
  const [repoErr, setRepoErr] = useState<string | null>(null);
  const [repo, setRepo] = useState<CatalogRepo | null>(null);
  const [target, setTarget] = useState<InstallTarget | null>(null);

  const curatedQ = useQuery({ queryKey: [...qk.catalog, 'curated'], queryFn: () => ep.catalogCurated(), retry: false });
  const ollamaQ = useQuery({ queryKey: [...qk.catalog, 'ollama'], queryFn: () => ep.ollamaModels(), retry: false });
  const modelsQ = useQuery({ queryKey: qk.models, queryFn: () => ep.models() });
  const hfOff = disabledFlag(curatedQ.error);
  const ollamaOff = disabledFlag(ollamaQ.error);
  const bothOff = !!hfOff && !!ollamaOff;
  const downloadsQ = useQuery({
    queryKey: qk.downloads,
    queryFn: () => ep.downloads({ limit: 50 }),
    enabled: !bothOff && (curatedQ.isFetched || ollamaQ.isFetched),
    retry: false,
    refetchInterval: (q) => (q.state.data?.data.some(isActive) ? 2000 : false),
  });
  const searchQ = useQuery({ queryKey: [...qk.catalog, 'search', searched], queryFn: () => ep.catalogSearch(searched, 20), enabled: !!searched, retry: false });

  const installed = new Set((modelsQ.data?.data ?? []).map((m) => m.name));

  const openRepo = useMutation({
    mutationFn: ({ id }: { id: string; pick?: CuratedModel }) => ep.catalogFiles(id),
    onMutate: () => {
      setRepoErr(null);
      setTarget(null);
    },
    onSuccess: (r, { pick }) => {
      setRepo(r);
      if (pick) {
        const v = r.variants.find((x) => x.files.includes(pick.file));
        if (v) setTarget({ kind: 'hf', repo: r, variant: v, pick });
        else setRepoErr(`${pick.file} is not in this repo any more; choose another file.`);
      }
    },
    onError: (e) => {
      setRepo(null);
      setRepoErr(errorText(e));
    },
  });

  const cancel = useMutation({
    mutationFn: (d: Download) => ep.cancelDownload(d.id),
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.downloads }),
    onError: (e) => setErr(errorText(e)),
  });

  function search(e: FormEvent): void {
    e.preventDefault();
    const q = query.trim();
    if (!q) return setRepoErr('Type something to search for, for example qwen3 or gemma.');
    setRepoErr(null);
    setSearched(q);
  }

  function openTyped(e: FormEvent): void {
    e.preventDefault();
    const r = repoInput.trim();
    if (!validRepo(r)) {
      setRepo(null);
      setRepoErr('A repo is owner/name, for example ggml-org/Qwen3-0.6B-GGUF.');
      return;
    }
    openRepo.mutate({ id: r });
  }

  const downloads = downloadsQ.data?.data ?? [];
  const ollama = ollamaQ.data;

  return (
    <ModelsFrame sub="Find a model, check it fits this machine, and install it.">
      <Notice kind="success">{info}</Notice>
      <Notice kind="error">{err}</Notice>
      {hfOff ? <FlagOff flag={hfOff} what="The Hugging Face catalog" /> : null}

      {downloads.length ? (
        <Sec title="Installs" sub="Downloads keep going if you leave this page.">
          <ul className="dl-list">
            {downloads.map((d) => (
              <DownloadRow key={d.id} d={d} busy={cancel.isPending} onCancel={() => cancel.mutate(d)} />
            ))}
          </ul>
        </Sec>
      ) : null}

      {!hfOff ? (
        <Tabs defaultValue="picked" className="catalog-tabs">
          <TabsList label="Where to look">
            <TabsTrigger value="picked">Picked for you</TabsTrigger>
            <TabsTrigger value="hf">Hugging Face</TabsTrigger>
          </TabsList>
          <TabsContent value="picked">
            {curatedQ.isError && !hfOff ? <Notice kind="error">{errorText(curatedQ.error)}</Notice> : null}
            {curatedQ.isPending ? <p role="status" className="lbl">Loading the catalog…</p> : null}
            {curatedQ.data ? (
              <div className="table-scroll">
                <table className="t catalog-table">
                  <caption className="sr-only">Models picked for this server</caption>
                  <thead>
                    <tr>
                      <th scope="col">Model</th>
                      <th scope="col">Size</th>
                      <th scope="col">This machine</th>
                      <th scope="col">Licence</th>
                      <th scope="col" className="actions">
                        <span className="sr-only">Actions</span>
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {curatedQ.data.data.map((c) => (
                      <tr key={`${c.repo}/${c.file}`}>
                        <td>
                          <span className="mono">{c.name}</span>
                          <span className="lbl block">
                            {c.display_name} · {c.description}
                          </span>
                        </td>
                        <td className="mono">{megabytes(c.size_mb)}</td>
                        <td>{installed.has(c.name) ? 'Installed' : <span className="lbl">Checked when you install</span>}</td>
                        <td>{licenceText(c.license)}</td>
                        <td className="actions">
                          {installed.has(c.name) ? (
                            <Link to="/admin/models" className="btn sm ghost">
                              Open
                            </Link>
                          ) : (
                            <Button size="sm" onClick={() => openRepo.mutate({ id: c.repo, pick: c })} disabled={openRepo.isPending} aria-label={`Install ${c.display_name}`}>
                              Install
                            </Button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : null}
          </TabsContent>
          <TabsContent value="hf">
            <form className="inline-form" onSubmit={search} role="search">
              <Field label="Search models" id="hf-q">
                {(p) => <Input {...p} type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="qwen3, gemma, embed…" />}
              </Field>
              <Button type="submit">Search</Button>
            </form>
            {searchQ.isFetching ? <p role="status" className="lbl">Searching…</p> : null}
            {searchQ.isError ? <Notice kind="error">{errorText(searchQ.error)}</Notice> : null}
            {searchQ.data ? (
              searchQ.data.data.length === 0 ? (
                <p className="lbl">Nothing found for “{searched}”.</p>
              ) : (
                <div className="table-scroll">
                  <table className="t">
                    <caption className="sr-only">Search results</caption>
                    <thead>
                      <tr>
                        <th scope="col">Repo</th>
                        <th scope="col">Downloads</th>
                        <th scope="col">Licence</th>
                        <th scope="col" className="actions">
                          <span className="sr-only">Actions</span>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {searchQ.data.data.map((m) => (
                        <tr key={m.id}>
                          <td>
                            <span className="mono">{m.id}</span>
                            {gatedLabel(m.gated) ? <span className="lbl block">{gatedLabel(m.gated)}</span> : null}
                          </td>
                          <td className="mono">{num(m.downloads)}</td>
                          <td>{licenceText(m.license)}</td>
                          <td className="actions">
                            <Button size="sm" onClick={() => openRepo.mutate({ id: m.id })} aria-label={`Show files of ${m.id}`}>
                              Show files
                            </Button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : null}
          </TabsContent>
        </Tabs>
      ) : null}

      {!hfOff ? (
        <Sec title="Install from a link" sub="A Hugging Face repository, as owner/name.">
          <form className="inline-form" onSubmit={openTyped} noValidate>
            <Field label="Hugging Face repository" id="hf-repo">
              {(p) => <Input {...p} className="mono" value={repoInput} onChange={(e) => setRepoInput(e.target.value)} placeholder="owner/name" spellCheck={false} />}
            </Field>
            <Button type="submit" disabled={openRepo.isPending}>
              Check it
            </Button>
          </form>
        </Sec>
      ) : null}
      {repoErr ? <Notice kind="error">{repoErr}</Notice> : null}
      {openRepo.isPending ? <p role="status" className="lbl">Reading the repository…</p> : null}
      {repo ? <RepoSheet repo={repo} onInstall={(v) => setTarget({ kind: 'hf', repo, variant: v })} /> : null}

      {ollamaOff ? (
        <FlagOff flag={ollamaOff} what="Importing from Ollama" />
      ) : (
        <Sec title="Import from Ollama" sub="Importing reuses the files Ollama already has, so nothing downloads again.">
          {ollamaQ.isError ? <Notice kind="error">{errorText(ollamaQ.error)}</Notice> : null}
          {ollama && !ollama.dir_found ? (
            <p className="lbl" data-testid="no-ollama">
              No Ollama store on this machine. Set <span className="mono">catalog.ollama.dir</span> in the config file if it is somewhere else.
            </p>
          ) : null}
          {ollama?.dir_found && ollama.data.length === 0 ? <p className="lbl">Ollama has no models on this machine.</p> : null}
          {ollama?.dir_found && ollama.data.length ? (
            <ul className="ollama-list">
              {ollama.data.map((m: OllamaModel) => (
                <li key={`${m.namespace}/${m.ollama_name}:${m.tag}`}>
                  <span className="mono">
                    {ollamaName(m)}:{m.tag}
                  </span>
                  <span className="mono lbl">{bytes(m.size)}</span>
                  {m.compatible ? null : <span className="lbl">{m.note ?? 'Cannot run here'}</span>}
                  <Button size="sm" disabled={!m.compatible} onClick={() => setTarget({ kind: 'ollama', model: m })} aria-label={`Import ${ollamaName(m)}:${m.tag}`}>
                    Import
                  </Button>
                </li>
              ))}
            </ul>
          ) : null}
        </Sec>
      )}

      <InstallDialog
        target={target}
        onClose={() => setTarget(null)}
        onStarted={(job, kind) => {
          setTarget(null);
          qc.setQueryData(qk.downloads, (old: { data: Download[] } | undefined) => ({ object: 'list', data: [job, ...(old?.data ?? []).filter((d) => d.id !== job.id)] }));
          void qc.invalidateQueries({ queryKey: qk.downloads });
          setInfo(`${job.model_name}: ${kind === 'hf' ? 'download' : 'import'} started. ${AFTER}`);
        }}
        onFlagOff={(flag) => setErr(flag === FLAG_CATALOG || flag === FLAG_OLLAMA ? `Turned off: ${flag}` : null)}
      />
    </ModelsFrame>
  );
}
