// /orgs: the organisations you are in (GET /v1/orgs), and making one: yourself with
// `orgs.self_create`, or for someone else as a server admin (POST /admin/orgs). Server admins
// also see every organisation on the server; they manage one from inside only as a member.
import { useEffect, useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { Organization } from '../../lib/api/types';
import { num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { DOCS } from '../../lib/docsLinks';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PageHead } from '../../app/shell/PageHead';
import { Sec } from '../../app/shell/Section';
import { OrgsOff, useOrgFlags } from './OrgFrame';
import { orgErrorText, roleLabel, slugFrom, validSlug } from './orgText';

function CreateOrgDialog({ open, onClose, admin }: { open: boolean; onClose: () => void; admin: boolean }) {
  const qc = useQueryClient();
  const [name, setName] = useState('');
  const [slug, setSlug] = useState('');
  const [slugTouched, setSlugTouched] = useState(false);
  const [owner, setOwner] = useState('');
  const [err, setErr] = useState<[string | null, string] | null>(null);
  useEffect(() => {
    if (open) {
      setName('');
      setSlug('');
      setSlugTouched(false);
      setOwner('');
      setErr(null);
    }
  }, [open]);

  const save = useMutation({
    mutationFn: () => {
      const body = { name: name.trim(), slug: slug.trim() };
      // A server admin naming someone else makes the org for them; otherwise the caller owns it.
      return admin && owner.trim() ? ep.adminCreateOrg({ ...body, owner_email: owner.trim() }) : ep.createOrg(body);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.myOrgs });
      void qc.invalidateQueries({ queryKey: qk.orgs });
      onClose();
    },
    onError: (e) => setErr([e instanceof ApiError ? e.param : null, orgErrorText(e)]),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    if (!name.trim()) return setErr(['name', 'Give the organisation a name.']);
    if (!validSlug(slug.trim())) return setErr(['slug', 'The short name is 2 to 40 lowercase letters, digits and dashes.']);
    setErr(null);
    save.mutate();
  }
  const e = (k: string) => (err && err[0] === k ? err[1] : null);

  return (
    <Dialog open={open} onClose={onClose} title="New organisation" description="A company, a class or a project group. People in it can share models, keys and usage.">
      <form className="dlg-body" onSubmit={submit} noValidate aria-label="New organisation">
        <Field label="Name" id="org-name" error={e('name')}>
          {(p) => (
            <Input
              {...p}
              maxLength={80}
              value={name}
              onChange={(ev) => {
                setName(ev.target.value);
                if (!slugTouched) setSlug(slugFrom(ev.target.value));
              }}
            />
          )}
        </Field>
        <Field label="Short name" id="org-slug" hint="Lowercase letters, digits and dashes; must be unused" error={e('slug')}>
          {(p) => (
            <Input
              {...p}
              className="mono"
              autoComplete="off"
              value={slug}
              onChange={(ev) => {
                setSlugTouched(true);
                setSlug(ev.target.value);
              }}
            />
          )}
        </Field>
        {admin ? (
          <Field label="Owner’s email (optional)" id="org-owner" hint="Make it for someone else: their account must exist. Leave empty to own it yourself." error={e('owner_email')}>
            {(p) => <Input {...p} type="email" autoComplete="off" value={owner} onChange={(ev) => setOwner(ev.target.value)} />}
          </Field>
        ) : null}
        {err && !['name', 'slug', 'owner_email'].includes(err[0] ?? '') ? (
          <p className="hint error" role="alert">
            {err[1]}
          </p>
        ) : null}
        <div className="dlg-foot">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={save.isPending}>
            {save.isPending ? 'Creating…' : 'Create organisation'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function OrgTable({ orgs, caption, mine, linked }: { orgs: Organization[]; caption: string; mine: boolean; linked: Set<string> }) {
  return (
    <div className="table-scroll">
      <table className="t">
        <caption className="sr-only">{caption}</caption>
        <thead>
          <tr>
            <th scope="col">Organisation</th>
            {mine ? <th scope="col">Your role</th> : null}
            <th scope="col">Members</th>
            <th scope="col">Made</th>
          </tr>
        </thead>
        <tbody>
          {orgs.map((o) => (
            <tr key={o.id} data-testid="org-row">
              <td>
                {linked.has(o.id) ? (
                  <Link to="/orgs/$orgId" params={{ orgId: o.id }} className="link">
                    {o.name}
                  </Link>
                ) : (
                  <span>{o.name}</span>
                )}
                <span className="lbl block mono">{o.slug}</span>
              </td>
              {mine ? <td>{roleLabel(o.role)}</td> : null}
              <td className="mono">{num(o.members_count)}</td>
              <td>{when(o.created_at)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function Orgs() {
  const { user } = useSession();
  const admin = user?.role === 'admin';
  const { enabled, selfCreate } = useOrgFlags();
  const on = enabled === true;
  const mineQ = useQuery({ queryKey: qk.myOrgs, queryFn: () => ep.myOrgs(), enabled: on, retry: false });
  const allQ = useQuery({ queryKey: [...qk.orgs, 'all'], queryFn: () => ep.orgs({ limit: 200 }), enabled: on && admin, retry: false });
  const [creating, setCreating] = useState(false);

  if (enabled === false) return <OrgsOff />;

  const mine = mineQ.data?.data ?? [];
  const linked = new Set(mine.map((o) => o.id));
  const all = allQ.data?.data ?? [];
  const mayCreate = admin || selfCreate;

  return (
    <>
      <PageHead
        title="Organisations"
        sub="Groups of people who share models, keys and usage. Your personal use stays your own."
        docs={DOCS.orgs}
        actions={
          mayCreate ? (
            <Button variant="primary" onClick={() => setCreating(true)}>
              <Plus className="ico" aria-hidden="true" />
              New organisation
            </Button>
          ) : null
        }
      />
      <Sec title="Your organisations">
        <Notice kind="error">{mineQ.isError ? orgErrorText(mineQ.error) : null}</Notice>
        {mineQ.data && mine.length === 0 ? (
          <p className="lbl">
            You are not in any organisation.{' '}
            {mayCreate ? 'Make one with New organisation, or ask an admin of one to add you.' : 'Ask an admin of one to add you.'}
          </p>
        ) : mine.length ? (
          <OrgTable orgs={mine} caption="Your organisations" mine linked={linked} />
        ) : null}
      </Sec>
      {admin ? (
        <Sec title="Every organisation on this server" sub="As a server admin you can make organisations for others. To manage one from inside, its owner adds you as a member.">
          <Notice kind="error">{allQ.isError ? orgErrorText(allQ.error) : null}</Notice>
          {allQ.data && all.length === 0 ? <p className="lbl">No organisations yet.</p> : all.length ? <OrgTable orgs={all} caption="Every organisation" mine={false} linked={linked} /> : null}
        </Sec>
      ) : null}
      <CreateOrgDialog open={creating} onClose={() => setCreating(false)} admin={admin} />
    </>
  );
}
