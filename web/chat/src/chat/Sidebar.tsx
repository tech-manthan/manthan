// The sidebar: organisation, new chat, search, projects, the chats by day, and the person with
// their plan and today's tokens.
import { useEffect, useRef, useState } from 'react';
import { Link, useNavigate, useRouterState } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Archive, Folder, MoreHorizontal, PanelLeftClose, Pencil, Pin, PinOff, Plus, Search, Settings, SquarePen, Trash2 } from 'lucide-react';
import { ep } from '../lib/api/endpoints';
import { api } from '../lib/api/client';
import { qk } from '../lib/query';
import { ThemeMenu, useTheme } from '@manthan/theme';
import { useFlags, useMe } from '../app/data';
import { group } from './groups';
import { Mark } from '../components/Mark';
import { Menu } from '../components/Menu';
import type { Conversation } from '../lib/api/types';

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return v;
}

export function Sidebar({ onClose }: { onClose: () => void }) {
  const flags = useFlags();
  const me = useMe();
  const { theme } = useTheme();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const current = useRouterState({ select: (s) => s.location.pathname });
  const [q, setQ] = useState('');
  const term = useDebounced(q.trim(), 250);
  const searchOn = flags.on('chat.search.enabled');
  const chats = useQuery({ queryKey: qk.chats({ q: searchOn ? term : '' }), queryFn: () => ep.chats(searchOn && term ? { q: term } : {}) });
  const projectsOn = flags.on('chat.projects.enabled');
  const projects = useQuery({ queryKey: qk.projects, queryFn: () => ep.projects(), enabled: projectsOn });
  const orgsOn = flags.on('orgs.enabled');
  const orgs = useQuery({ queryKey: ['orgs'], queryFn: () => ep.orgs(), enabled: orgsOn, retry: false });
  const [org, setOrg] = useState<string | null>(api.org);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const switchOrg = (id: string | null): void => {
    api.org = id;
    setOrg(id);
    void qc.invalidateQueries();
    void navigate({ to: '/' });
  };

  const newProject = useMutation({
    mutationFn: () => ep.createProject({ name: 'New project' }),
    onSuccess: (p) => {
      void qc.invalidateQueries({ queryKey: qk.projects });
      void navigate({ to: '/p/$projectId', params: { projectId: p.id } });
    },
  });

  const user = me.data;
  const orgName = orgs.data?.data.find((o) => o.id === org)?.name;
  const title = orgName ?? theme.productName;
  const used = user ? user.usage_today.total_tokens : 0;
  const cap = user?.plan.tokens_per_day ?? 0;
  const pct = cap > 0 ? Math.min(100, Math.round((used / cap) * 100)) : 0;
  const list = (chats.data?.data ?? []).filter((c) => !c.project_id || term);

  return (
    <nav className="csb" aria-label="Chats">
      <div className="org">
        <span className="otile" aria-hidden="true">
          {title.slice(0, 1).toUpperCase()}
        </span>
        {orgsOn && (orgs.data?.data.length ?? 0) > 0 ? (
          <Menu
            label="Switch organisation"
            trigger={<span className="name">{title}</span>}
            items={[
              { label: 'Personal', onSelect: () => switchOrg(null), checked: org === null },
              ...(orgs.data?.data ?? []).map((o) => ({ label: o.name, onSelect: () => switchOrg(o.id), checked: org === o.id })),
            ]}
          />
        ) : (
          <span className="name">{title}</span>
        )}
        <button type="button" className="ib phone-only" style={{ marginLeft: 'auto' }} aria-label="Close the menu" onClick={onClose}>
          <PanelLeftClose size={16} />
        </button>
      </div>
      <Link to="/" className="sbbtn pri">
        <SquarePen size={16} />
        New chat
      </Link>
      {searchOn ? (
        <label className="search">
          <Search size={15} className="mu" />
          <span className="sr-only">Search chats</span>
          <input ref={searchRef} value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search chats" type="search" />
          <span className="kbd" aria-hidden="true">
            ⌘ K
          </span>
        </label>
      ) : null}
      <div className="csb-list">
        {projectsOn && !term ? (
          <>
            <div className="grp row">
              <span className="grow">Projects</span>
              <button type="button" className="ib sm" aria-label="New project" onClick={() => newProject.mutate()}>
                <Plus size={14} />
              </button>
            </div>
            {(projects.data?.data ?? []).map((p) => (
              <Link key={p.id} to="/p/$projectId" params={{ projectId: p.id }} className={current.endsWith(`/p/${p.id}`) ? 'hi2 cur' : 'hi2'}>
                <Folder size={15} className="mu" />
                <span className="t">{p.name}</span>
              </Link>
            ))}
            {(projects.data?.data.length ?? 0) === 0 ? <div className="hi2 mu">No projects yet</div> : null}
          </>
        ) : null}
        {term && list.length === 0 && !chats.isFetching ? <p className="mu grp">No chats match.</p> : null}
        {group(list).map((g) => (
          <div key={g.label}>
            <div className="grp">{term ? 'Results' : g.label}</div>
            {g.items.map((c) => (
              <ChatItem key={c.id} chat={c} current={current.endsWith(`/c/${c.id}`)} />
            ))}
          </div>
        ))}
        {chats.isError ? <p className="notice err">The chats could not be loaded.</p> : null}
      </div>
      <div className="sbfoot">
        {user?.prompt_logging ? (
          <p className="notice" role="note">
            Prompts are logged on this server.
          </p>
        ) : null}
        <div className="row">
          <span className="otile avatar" aria-hidden="true">
            {(user?.display_name || user?.email || '?').slice(0, 1).toUpperCase()}
          </span>
          <span className="col grow" style={{ lineHeight: 1.3 }}>
            <span className="ellipsis" style={{ fontWeight: 500 }}>
              {user?.display_name || user?.email}
            </span>
            <span className="mu ellipsis" style={{ fontSize: 12 }}>
              {user ? `${user.plan.display_name || user.plan.name} plan` : ''}
            </span>
          </span>
          <ThemeMenu align="end" side="top" />
          <Link to="/settings" className="ib" aria-label="Settings">
            <Settings size={16} />
          </Link>
        </div>
        {flags.on('chat.quota_meter.enabled') && cap > 0 ? (
          <div className="col" style={{ gap: 4 }}>
            <div className="row mu" style={{ fontSize: 12, justifyContent: 'space-between' }}>
              <span>Today's tokens</span>
              <span>{pct}% of your plan</span>
            </div>
            <span className="meter wide" role="meter" aria-label="Today's tokens" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
              <i>
                <b style={{ width: `${pct}%` }} />
              </i>
            </span>
          </div>
        ) : null}
        <div className="rom">
          <Mark size={14} />
          Runs on Manthan
        </div>
      </div>
    </nav>
  );
}

function ChatItem({ chat, current }: { chat: Conversation; current: boolean }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [renaming, setRenaming] = useState(false);
  const [title, setTitle] = useState(chat.title);
  const done = (): void => {
    void qc.invalidateQueries({ queryKey: qk.chatsAll });
    void qc.invalidateQueries({ queryKey: qk.chat(chat.id) });
  };
  const update = useMutation({ mutationFn: (b: Parameters<typeof ep.updateChat>[1]) => ep.updateChat(chat.id, b), onSuccess: done });
  const remove = useMutation({
    mutationFn: () => ep.deleteChat(chat.id),
    onSuccess: () => {
      done();
      if (current) void navigate({ to: '/' });
    },
  });
  if (renaming) {
    return (
      <form
        className="hi2 cur"
        onSubmit={(e) => {
          e.preventDefault();
          setRenaming(false);
          if (title.trim() && title !== chat.title) update.mutate({ title: title.trim() });
        }}
      >
        <input
          aria-label="Chat title"
          className="field"
          value={title}
          autoFocus
          maxLength={200}
          onChange={(e) => setTitle(e.target.value)}
          onBlur={() => setRenaming(false)}
          onKeyDown={(e) => e.key === 'Escape' && setRenaming(false)}
        />
      </form>
    );
  }
  return (
    <div className={current ? 'hi2 cur' : 'hi2'}>
      <Link to="/c/$chatId" params={{ chatId: chat.id }} className="t" style={{ textDecoration: 'none' }}>
        {chat.title || 'New chat'}
      </Link>
      <Menu
        label={`Actions for ${chat.title || 'this chat'}`}
        trigger={<MoreHorizontal size={15} />}
        iconButton
        items={[
          { label: 'Rename', icon: <Pencil size={14} />, onSelect: () => setRenaming(true) },
          chat.pinned
            ? { label: 'Unpin', icon: <PinOff size={14} />, onSelect: () => update.mutate({ pinned: false }) }
            : { label: 'Pin', icon: <Pin size={14} />, onSelect: () => update.mutate({ pinned: true }) },
          { label: 'Archive', icon: <Archive size={14} />, onSelect: () => update.mutate({ archived: true }) },
          {
            label: 'Delete',
            icon: <Trash2 size={14} />,
            danger: true,
            onSelect: () => {
              if (window.confirm('Delete this chat? This cannot be undone.')) remove.mutate();
            },
          },
        ]}
      />
    </div>
  );
}
