// /admin/people: everyone with an account (rows 35–43): search and filters, the table, the
// invite dialog, adding an account directly, and the person drawer.
import { useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { UserPlus } from 'lucide-react';
import { ep, type UserFilter } from '../../lib/api/endpoints';
import type { AdminUser } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PeopleFrame } from '../../app/shell/Section';
import { ago } from '../keys/keyText';
import { compact } from '../overview/summary';
import { AddAccountDialog } from './AddAccount';
import { InviteDialog } from './InviteDialog';
import { PersonDrawer } from './PersonDrawer';
import { initials } from './peopleText';

export function People() {
  const { user: me } = useSession();
  const [draft, setDraft] = useState<UserFilter>({ q: '', role: '', status: '' , plan: '' });
  const [filter, setFilter] = useState<UserFilter>({});
  const [inviting, setInviting] = useState(false);
  const [adding, setAdding] = useState(false);
  const [open, setOpen] = useState<AdminUser | null>(null);
  const now = Math.floor(Date.now() / 1000);

  const plansQ = useQuery({ queryKey: qk.plans, queryFn: () => ep.plans() });
  const waitQ = useQuery({ queryKey: [...qk.waitlist, 'pending'], queryFn: () => ep.waitlist({ status: 'pending', limit: 100 }), retry: false });
  const usersQ = useInfiniteQuery({
    queryKey: [...qk.users, 'list', filter],
    queryFn: ({ pageParam }) => ep.users({ ...filter, limit: 50, after: pageParam }),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => (last.has_more && last.last_id ? last.last_id : undefined),
  });
  const users = usersQ.data?.pages.flatMap((p) => p.data) ?? [];
  const filtered = Object.values(filter).some(Boolean);
  const justMe = !filtered && usersQ.data && !usersQ.hasNextPage && users.length <= 1;

  function apply(e: FormEvent): void {
    e.preventDefault();
    const f: UserFilter = {};
    if (draft.q?.trim()) f.q = draft.q.trim();
    if (draft.role) f.role = draft.role;
    if (draft.status) f.status = draft.status;
    if (draft.plan) f.plan = draft.plan;
    setFilter(f);
  }

  const waiting = waitQ.data?.data.length ?? 0;
  const actions = (
    <>
      <Button variant="ghost" onClick={() => setAdding(true)}>
        Add an account
      </Button>
      <Button variant="primary" onClick={() => setInviting(true)}>
        <UserPlus className="ico" aria-hidden="true" />
        Invite people
      </Button>
    </>
  );

  return (
    <PeopleFrame actions={actions}>
      {waiting ? (
        <p className="lbl">
          <Link to="/admin/people/invites" className="link">
            {waiting} waiting to join
          </Link>
        </p>
      ) : null}
      {justMe ? (
        <section className="state" aria-labelledby="ppl-empty">
          <h2 id="ppl-empty">It’s just you so far</h2>
          <p>Invite teammates by email or with a link. Everyone gets their own keys and their own limits, and you can see what each person uses.</p>
          <div className="row-gap">
            <Button variant="primary" onClick={() => setInviting(true)}>
              Invite people
            </Button>
            <Link to="/admin/people/invites" className="btn ghost">
              Change who can sign up
            </Link>
          </div>
        </section>
      ) : null}
      <form className="filters inline-form" onSubmit={apply} role="search" aria-label="Find people">
        <Field label="Search people" id="u-q">
          {(p) => <Input {...p} type="search" value={draft.q ?? ''} onChange={(e) => setDraft({ ...draft, q: e.target.value })} placeholder="Name or email" />}
        </Field>
        <Field label="Role" id="u-role">
          {(p) => (
            <Select {...p} value={draft.role ?? ''} onChange={(e) => setDraft({ ...draft, role: e.target.value })}>
              <option value="">Any role</option>
              <option value="admin">Admin</option>
              <option value="member">Member</option>
            </Select>
          )}
        </Field>
        <Field label="Status" id="u-status">
          {(p) => (
            <Select {...p} value={draft.status ?? ''} onChange={(e) => setDraft({ ...draft, status: e.target.value })}>
              <option value="">Any status</option>
              <option value="active">Active</option>
              <option value="disabled">Disabled</option>
            </Select>
          )}
        </Field>
        <Field label="Plan" id="u-plan">
          {(p) => (
            <Select {...p} value={draft.plan ?? ''} onChange={(e) => setDraft({ ...draft, plan: e.target.value })}>
              <option value="">Any plan</option>
              {(plansQ.data?.data ?? []).map((pl) => (
                <option key={pl.id} value={pl.name}>
                  {pl.display_name}
                </option>
              ))}
            </Select>
          )}
        </Field>
        <Button type="submit">Search</Button>
      </form>
      <Notice kind="error">{usersQ.isError ? errorText(usersQ.error) : null}</Notice>
      <div className="table-scroll">
        <table className="t people-table">
          <caption className="sr-only">People</caption>
          <thead>
            <tr>
              <th scope="col">Person</th>
              <th scope="col">Role</th>
              <th scope="col">Status</th>
              <th scope="col">Plan</th>
              <th scope="col">Tokens today</th>
              <th scope="col">Last signed in</th>
              <th scope="col" className="actions">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {usersQ.isPending ? (
              <tr>
                <td colSpan={7} className="dim" role="status">
                  Loading people…
                </td>
              </tr>
            ) : null}
            {users.map((u) => (
              <tr key={u.id} className={u.status === 'disabled' ? 'dim' : undefined} data-testid="person-row">
                <td>
                  <span className="person">
                    <span className="avatar sm" aria-hidden="true">
                      {initials(u.display_name, u.email)}
                    </span>
                    <span>
                      <span className="person-name">{u.display_name || 'No name yet'}</span>
                      <span className="lbl block">{u.email}</span>
                    </span>
                  </span>
                </td>
                <td>{u.role === 'admin' ? 'Admin' : 'Member'}{u.id === me?.id ? <span className="lbl"> (you)</span> : null}</td>
                <td>
                  {u.status === 'active' ? 'Active' : 'Disabled'}
                  {!u.email_verified ? <span className="lbl block">Email not confirmed</span> : null}
                </td>
                <td>{u.plan.display_name}</td>
                <td className="mono">
                  {compact(u.usage_today.total_tokens)}
                  {u.plan.tokens_per_day ? <span className="lbl"> / {compact(u.plan.tokens_per_day)}</span> : null}
                </td>
                <td>{ago(u.last_login_at, now)}</td>
                <td className="actions">
                  <Button size="sm" variant="ghost" onClick={() => setOpen(u)} aria-label={`Manage ${u.email}`}>
                    Manage
                  </Button>
                </td>
              </tr>
            ))}
            {usersQ.data && users.length === 0 ? (
              <tr>
                <td colSpan={7} className="dim">
                  Nobody matches.
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>
      </div>
      <div className="row-gap">
        {usersQ.hasNextPage ? (
          <Button onClick={() => void usersQ.fetchNextPage()} disabled={usersQ.isFetchingNextPage}>
            Load more
          </Button>
        ) : null}
        <span className="lbl">{num(users.length)} shown</span>
      </div>

      <InviteDialog open={inviting} onClose={() => setInviting(false)} />
      <AddAccountDialog open={adding} onClose={() => setAdding(false)} plans={plansQ.data?.data ?? []} />
      <PersonDrawer person={open} plans={plansQ.data?.data ?? []} onClose={() => setOpen(null)} onChanged={(u) => setOpen(u)} />
    </PeopleFrame>
  );
}
