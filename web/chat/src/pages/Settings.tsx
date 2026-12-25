// Settings: profile, custom instructions, memory, data controls, API keys, appearance.
import { useEffect, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Menu as MenuIcon } from 'lucide-react';
import { ep } from '../lib/api/endpoints';
import { qk } from '../lib/query';
import { consoleBase } from '../lib/base';
import { signOut } from '../lib/session';
import { useTheme } from '../lib/theme/provider';
import { useFlags, useMe, useModels, useSettings } from '../app/data';
import { useShell } from '../app/Shell';

const SECTIONS = ['Profile', 'Personalisation', 'Memory', 'Data controls', 'API keys', 'Appearance'] as const;
type Section = (typeof SECTIONS)[number];
const INSTRUCTIONS_MAX = 1500;

function days(seconds: number): string {
  if (!seconds) return 'Until you delete them';
  const d = Math.round(seconds / 86_400);
  return d >= 1 ? `${d} day${d === 1 ? '' : 's'}` : `${Math.round(seconds / 3600)} hours`;
}

function Panel({ id, title, children }: { id: string; title: string; children: ReactNode }) {
  return (
    <section className="panel" id={id} aria-labelledby={`${id}-h`}>
      <h2 id={`${id}-h`}>{title}</h2>
      {children}
    </section>
  );
}

export function SettingsPage() {
  const shell = useShell();
  const qc = useQueryClient();
  const flags = useFlags();
  const me = useMe();
  const models = useModels();
  const settings = useSettings();
  const theme = useTheme();
  const [section, setSection] = useState<Section>('Profile');
  const [instructions, setInstructions] = useState('');
  const [saved, setSaved] = useState(false);
  const [newMemory, setNewMemory] = useState('');
  useEffect(() => setInstructions(settings.data?.custom_instructions ?? ''), [settings.data?.custom_instructions]);
  const memoryOn = flags.on('chat.memory.enabled');
  const memory = useQuery({ queryKey: qk.memory, queryFn: () => ep.memory(), enabled: memoryOn });
  const update = useMutation({
    mutationFn: (b: Parameters<typeof ep.updateSettings>[0]) => ep.updateSettings(b),
    onSuccess: (s) => {
      qc.setQueryData(qk.settings, s);
      setSaved(true);
      setTimeout(() => setSaved(false), 1500);
    },
  });
  const remember = useMutation({
    mutationFn: () => ep.remember(newMemory.trim()),
    onSuccess: () => {
      setNewMemory('');
      void qc.invalidateQueries({ queryKey: qk.memory });
    },
  });
  const forget = useMutation({ mutationFn: (id: string) => ep.forget(id), onSuccess: () => void qc.invalidateQueries({ queryKey: qk.memory }) });
  const forgetAll = useMutation({ mutationFn: () => ep.forgetAll(), onSuccess: () => void qc.invalidateQueries({ queryKey: qk.memory }) });
  const deleteAll = useMutation({ mutationFn: () => ep.deleteAllChats(), onSuccess: () => void qc.invalidateQueries({ queryKey: qk.chatsAll }) });

  const go = (s: Section): void => {
    setSection(s);
    document.getElementById(s.replace(/\s/g, '-').toLowerCase())?.scrollIntoView({ block: 'start', behavior: 'smooth' });
  };
  const user = me.data;
  const s = settings.data;
  return (
    <>
      <div className="ctop">
        <button type="button" className="ib phone-only" aria-label="Open the menu" onClick={shell.openMenu}>
          <MenuIcon size={18} />
        </button>
        <h1 className="title" style={{ fontSize: 16, margin: 0 }}>
          Settings
        </h1>
      </div>
      <div className="scroll">
        <div className="col760 page settings" style={{ maxWidth: 980 }}>
          <nav className="snav" aria-label="Settings sections">
            {SECTIONS.map((x) => (
              <button key={x} type="button" aria-current={section === x} onClick={() => go(x)}>
                {x}
              </button>
            ))}
          </nav>
          <div className="col" style={{ gap: 16 }}>
            <Panel id="profile" title="Profile">
              <div className="lrow">
                <span className="grow">Name</span>
                <span className="mu">{user?.display_name || '—'}</span>
              </div>
              <div className="lrow">
                <span className="grow">Email</span>
                <span className="mu">{user?.email}</span>
              </div>
              <div className="lrow">
                <span className="grow">Plan</span>
                <span className="mu">{user?.plan.display_name || user?.plan.name}</span>
              </div>
              <div className="lrow">
                <span className="grow">Default model for new chats</span>
                <select
                  className="field"
                  style={{ width: 'auto' }}
                  aria-label="Default model"
                  value={s?.default_model ?? ''}
                  onChange={(e) => update.mutate({ default_model: e.target.value })}
                >
                  <option value="">The first model of your plan</option>
                  {(models.data ?? []).map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.id}
                    </option>
                  ))}
                </select>
              </div>
              <div className="lrow">
                <span className="grow">Account, password and sign-in methods are in the console.</span>
                <a className="btn sm" href={`${consoleBase()}/account`}>
                  Open
                </a>
                <button type="button" className="btn sm" onClick={() => void signOut().then(() => window.location.assign(`${consoleBase()}/login`))}>
                  Sign out
                </button>
              </div>
            </Panel>

            <Panel id="personalisation" title="Custom instructions">
              {flags.on('chat.custom_instructions.enabled') ? (
                <>
                  <p className="mu">What should the assistant know about you, and how should it answer? This goes with every chat.</p>
                  <textarea
                    className="field"
                    aria-label="Custom instructions"
                    value={instructions}
                    maxLength={INSTRUCTIONS_MAX}
                    onChange={(e) => setInstructions(e.target.value)}
                    placeholder="For example: I work on payments. Answer briefly, with code in TypeScript."
                  />
                  <div className="row" style={{ marginTop: 8 }}>
                    <span className="mu grow" style={{ fontSize: 12 }}>
                      {instructions.length} / {INSTRUCTIONS_MAX}
                    </span>
                    {saved ? <span className="mu" role="status">Saved</span> : null}
                    <button type="button" className="btn pri sm" disabled={update.isPending || instructions === (s?.custom_instructions ?? '')} onClick={() => update.mutate({ custom_instructions: instructions })}>
                      Save
                    </button>
                  </div>
                </>
              ) : (
                <p className="mu">Your admin has not turned on custom instructions.</p>
              )}
            </Panel>

            <Panel id="memory" title="Memory">
              {memoryOn ? (
                <>
                  <div className="lrow">
                    <span className="grow col">
                      <span>Use memory in my chats</span>
                      <span className="mu" style={{ fontSize: 12 }}>Off by default. What you add here goes with every chat while this is on.</span>
                    </span>
                    <button type="button" role="switch" className="sw" aria-label="Use memory" aria-checked={s?.memory_enabled ?? false} onClick={() => update.mutate({ memory_enabled: !(s?.memory_enabled ?? false) })} />
                  </div>
                  <form
                    className="row"
                    style={{ margin: '8px 0' }}
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (newMemory.trim()) remember.mutate();
                    }}
                  >
                    <input className="field" aria-label="Something to remember" value={newMemory} maxLength={500} onChange={(e) => setNewMemory(e.target.value)} placeholder="Something to remember, e.g. I prefer metric units" />
                    <button type="submit" className="btn" disabled={!newMemory.trim()}>
                      Add
                    </button>
                  </form>
                  {(memory.data?.data ?? []).length === 0 ? (
                    <div className="empty">Nothing remembered yet.</div>
                  ) : (
                    <>
                      {(memory.data?.data ?? []).map((m) => (
                        <div className="lrow" key={m.id}>
                          <span className="grow">{m.content}</span>
                          <button type="button" className="btn sm" onClick={() => forget.mutate(m.id)}>
                            Delete
                          </button>
                        </div>
                      ))}
                      <button type="button" className="btn sm danger" onClick={() => window.confirm('Delete everything in memory?') && forgetAll.mutate()}>
                        Delete all memory
                      </button>
                    </>
                  )}
                </>
              ) : (
                <p className="mu">Your admin has not turned on memory.</p>
              )}
            </Panel>

            <Panel id="data-controls" title="Data controls">
              <div className="lrow">
                <span className="grow col">
                  <span>Chats are kept</span>
                  <span className="mu" style={{ fontSize: 12 }}>Chats not changed for this long are deleted.</span>
                </span>
                <span className="mu">{days(s?.retention_seconds ?? 0)}</span>
              </div>
              <div className="lrow">
                <span className="grow col">
                  <span>Prompt logging</span>
                  <span className="mu" style={{ fontSize: 12 }}>Set by your admin. When on, what you send is written to the server log.</span>
                </span>
                <span className={user?.prompt_logging ? '' : 'mu'}>{user?.prompt_logging ? 'On' : 'Off'}</span>
              </div>
              {flags.on('chat.export.enabled') ? (
                <div className="lrow">
                  <span className="grow">Export a chat from its More menu, as Markdown or JSON.</span>
                </div>
              ) : null}
              <div className="lrow">
                <span className="grow col">
                  <span>Delete all chats</span>
                  <span className="mu" style={{ fontSize: 12 }}>Your personal chats. Chats made in an organisation belong to it and stay.</span>
                </span>
                <button type="button" className="btn sm danger" disabled={deleteAll.isPending} onClick={() => window.confirm('Delete all your personal chats? This cannot be undone.') && deleteAll.mutate()}>
                  Delete all
                </button>
              </div>
              {deleteAll.isSuccess ? <p className="mu" role="status">{deleteAll.data.deleted} chats deleted.</p> : null}
            </Panel>

            <Panel id="api-keys" title="API keys">
              <div className="lrow">
                <span className="grow">Use the models from your own code with an API key.</span>
                <a className="btn sm" href={`${consoleBase()}/keys`}>
                  Manage in Keys
                </a>
              </div>
            </Panel>

            <Panel id="appearance" title="Appearance">
              <div className="lrow">
                <span className="grow">Theme (saved with your account)</span>
                <div className="seg" role="group" aria-label="Theme">
                  {(
                    [
                      ['light', 'Light'],
                      ['dark', 'Dark'],
                      ['system', 'Match the system'],
                    ] as const
                  ).map(([v, label]) => (
                    <button key={v} type="button" aria-pressed={(theme.choice ?? theme.theme.mode) === v} onClick={() => theme.setChoice(v)}>
                      {label}
                    </button>
                  ))}
                </div>
              </div>
            </Panel>
          </div>
        </div>
      </div>
    </>
  );
}
