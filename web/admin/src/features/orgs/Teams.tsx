// /orgs/$orgId/teams: teams inside the organisation. Admins create, rename and delete teams and
// put members of the organisation in them; everyone else sees them. Teams managed over SCIM
// are marked, since the directory changes them again at its next sync.
import { useEffect, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { Organization, Team } from '../../lib/api/types';
import { num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { Sec } from '../../app/shell/Section';
import { OrgFrame } from './OrgFrame';
import { canManage, orgErrorText, slugFrom, validSlug } from './orgText';

function TeamDialog({ org, editing, open, onClose }: { org: Organization; editing: Team | null; open: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const [name, setName] = useState('');
  const [slug, setSlug] = useState('');
  const [desc, setDesc] = useState('');
  const [err, setErr] = useState<[string | null, string] | null>(null);
  useEffect(() => {
    if (open) {
      setName(editing?.name ?? '');
      setSlug(editing?.slug ?? '');
      setDesc(editing?.description ?? '');
      setErr(null);
    }
  }, [open, editing]);
  const save = useMutation({
    mutationFn: () => {
      const body = { name: name.trim(), slug: slug.trim(), description: desc.trim() };
      return editing ? ep.updateTeam(org.id, editing.id, body) : ep.createTeam(org.id, body);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.teams(org.id) });
      onClose();
    },
    onError: (e) => setErr([e instanceof ApiError ? e.param : null, orgErrorText(e)]),
  });
  function submit(e: FormEvent): void {
    e.preventDefault();
    if (!name.trim()) return setErr(['name', 'Give the team a name.']);
    if (!validSlug(slug.trim())) return setErr(['slug', 'The short name is 2 to 40 lowercase letters, digits and dashes.']);
    setErr(null);
    save.mutate();
  }
  const e = (k: string) => (err && err[0] === k ? err[1] : null);
  return (
    <Dialog open={open} onClose={onClose} title={editing ? `Edit ${editing.name}` : 'New team'} description="Requests can name a team to count their usage against it.">
      <form className="dlg-body" onSubmit={submit} noValidate aria-label={editing ? 'Edit team' : 'New team'}>
        <Field label="Name" id="tm-name" error={e('name')}>
          {(p) => (
            <Input
              {...p}
              maxLength={80}
              value={name}
              onChange={(ev) => {
                setName(ev.target.value);
                if (!editing) setSlug(slugFrom(ev.target.value));
              }}
            />
          )}
        </Field>
        <Field label="Short name" id="tm-slug" hint="Lowercase letters, digits and dashes; unique in the organisation" error={e('slug')}>
          {(p) => <Input {...p} className="mono" autoComplete="off" value={slug} onChange={(ev) => setSlug(ev.target.value)} />}
        </Field>
        <Field label="Description (optional)" id="tm-desc">
          {(p) => <Textarea {...p} rows={2} value={desc} onChange={(ev) => setDesc(ev.target.value)} />}
        </Field>
        {err && !['name', 'slug'].includes(err[0] ?? '') ? (
          <p className="hint error" role="alert">
            {err[1]}
          </p>
        ) : null}
        <div className="dlg-foot">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={save.isPending}>
            {editing ? 'Save team' : 'Create team'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** One team's members, in a drawer: admins add members of the organisation and remove them. */
function TeamDrawer({ org, team, onClose }: { org: Organization; team: Team | null; onClose: () => void }) {
  const qc = useQueryClient();
  const manage = canManage(org.role);
  const tid = team?.id ?? '';
  const q = useQuery({ queryKey: qk.teamMembers(org.id, tid), queryFn: () => ep.teamMembers(org.id, tid), enabled: !!team, retry: false });
  const orgQ = useQuery({ queryKey: qk.orgMembers(org.id), queryFn: () => ep.orgMembers(org.id, { limit: 200 }), enabled: !!team && manage, retry: false });
  const [pick, setPick] = useState('');
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    setPick('');
    setErr(null);
  }, [tid]);
  const changed = () => {
    setErr(null);
    void qc.invalidateQueries({ queryKey: qk.teamMembers(org.id, tid) });
    void qc.invalidateQueries({ queryKey: qk.teams(org.id) });
  };
  const add = useMutation({
    mutationFn: (user: string) => ep.addTeamMember(org.id, tid, user),
    onSuccess: () => {
      setPick('');
      changed();
    },
    onError: (e) => setErr(orgErrorText(e)),
  });
  const remove = useMutation({ mutationFn: (user: string) => ep.removeTeamMember(org.id, tid, user), onSuccess: changed, onError: (e) => setErr(orgErrorText(e)) });

  const members = q.data?.data ?? [];
  const inTeam = new Set(members.map((m) => m.user_id));
  const candidates = (orgQ.data?.data ?? []).filter((m) => !inTeam.has(m.user_id));
  return (
    <Dialog open={team !== null} onClose={onClose} variant="drawer" title={team ? team.name : 'Team'} description={team?.description || undefined}>
      {team ? (
        <>
          {team.external_id ? <Notice kind="info">This team comes from your identity provider over SCIM. Changes made here may be undone at its next sync.</Notice> : null}
          <Notice kind="error">{err ?? (q.isError ? orgErrorText(q.error) : null)}</Notice>
          {manage ? (
            <form
              className="row-gap"
              aria-label="Add to the team"
              onSubmit={(e) => {
                e.preventDefault();
                if (pick) add.mutate(pick);
              }}
            >
              <Field label="Add a member of the organisation" id="tm-pick" className="compact">
                {(p) => (
                  <Select {...p} value={pick} onChange={(ev) => setPick(ev.target.value)}>
                    <option value="">Choose someone</option>
                    {candidates.map((m) => (
                      <option key={m.user_id} value={m.user_id}>
                        {m.display_name ? `${m.display_name} (${m.email})` : m.email}
                      </option>
                    ))}
                  </Select>
                )}
              </Field>
              <Button type="submit" size="sm" variant="primary" disabled={!pick || add.isPending}>
                Add to team
              </Button>
            </form>
          ) : null}
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">Members of the team {team.name}</caption>
              <thead>
                <tr>
                  <th scope="col">Person</th>
                  <th scope="col">Added</th>
                  <th scope="col" className="actions">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {members.map((m) => (
                  <tr key={m.user_id} data-testid="team-member-row">
                    <td>
                      {m.display_name || m.email}
                      {m.display_name ? <span className="lbl block">{m.email}</span> : null}
                    </td>
                    <td>{when(m.added_at)}</td>
                    <td className="actions">
                      {manage ? (
                        <Button size="sm" variant="ghost" aria-label={`Take ${m.display_name || m.email} off the team`} disabled={remove.isPending} onClick={() => remove.mutate(m.user_id)}>
                          Remove
                        </Button>
                      ) : null}
                    </td>
                  </tr>
                ))}
                {q.data && members.length === 0 ? (
                  <tr>
                    <td colSpan={3} className="dim">
                      Nobody is in this team yet.
                    </td>
                  </tr>
                ) : null}
              </tbody>
            </table>
          </div>
        </>
      ) : null}
    </Dialog>
  );
}

function TeamsBody({ org }: { org: Organization }) {
  const qc = useQueryClient();
  const manage = canManage(org.role);
  const q = useQuery({ queryKey: qk.teams(org.id), queryFn: () => ep.teams(org.id), retry: false });
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState<Team | null>(null);
  const [viewing, setViewing] = useState<Team | null>(null);
  const [deleting, setDeleting] = useState<Team | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const del = useMutation({
    mutationFn: (t: Team) => ep.deleteTeam(org.id, t.id),
    onSuccess: () => {
      setDeleting(null);
      void qc.invalidateQueries({ queryKey: qk.teams(org.id) });
    },
    onError: (e) => {
      setDeleting(null);
      setErr(orgErrorText(e));
    },
  });
  const teams = q.data?.data ?? [];
  return (
    <>
      <Notice kind="error">{err ?? (q.isError ? orgErrorText(q.error) : null)}</Notice>
      <Sec
        title="Teams"
        sub="Only members of the organisation can be in its teams."
        aside={
          manage ? (
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                setEditing(null);
                setOpen(true);
              }}
            >
              <Plus className="ico" aria-hidden="true" />
              New team
            </Button>
          ) : null
        }
      >
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Teams of {org.name}</caption>
            <thead>
              <tr>
                <th scope="col">Team</th>
                <th scope="col">Members</th>
                <th scope="col">Made</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {teams.map((t) => (
                <tr key={t.id} data-testid="team-row">
                  <td>
                    {t.name}
                    {t.external_id ? <span className="chip">SCIM</span> : null}
                    <span className="lbl block mono">{t.slug}</span>
                    {t.description ? <span className="lbl block">{t.description}</span> : null}
                  </td>
                  <td className="mono">{num(t.members_count)}</td>
                  <td>{when(t.created_at)}</td>
                  <td className="actions">
                    <div className="row-gap end">
                      <Button size="sm" variant="ghost" aria-label={`Members of the team ${t.name}`} onClick={() => setViewing(t)}>
                        Members
                      </Button>
                      {manage ? (
                        <>
                          <Button
                            size="sm"
                            variant="ghost"
                            aria-label={`Edit the team ${t.name}`}
                            onClick={() => {
                              setEditing(t);
                              setOpen(true);
                            }}
                          >
                            Edit
                          </Button>
                          <Button size="sm" variant="ghost" aria-label={`Delete the team ${t.name}`} onClick={() => setDeleting(t)}>
                            Delete
                          </Button>
                        </>
                      ) : null}
                    </div>
                  </td>
                </tr>
              ))}
              {q.data && teams.length === 0 ? (
                <tr>
                  <td colSpan={4} className="dim">
                    No teams yet.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
      </Sec>
      {manage ? <TeamDialog org={org} editing={editing} open={open} onClose={() => setOpen(false)} /> : null}
      <TeamDrawer org={org} team={viewing} onClose={() => setViewing(null)} />
      <Dialog open={deleting !== null} onClose={() => setDeleting(null)} title={deleting ? `Delete the team ${deleting.name}?` : 'Delete team'} description="Its members stay in the organisation. Usage records stay, without the team.">
        {deleting ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setDeleting(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={del.isPending} onClick={() => del.mutate(deleting)}>
              Delete team
            </Button>
          </div>
        ) : null}
      </Dialog>
    </>
  );
}

export function OrgTeams() {
  return <OrgFrame>{(org) => <TeamsBody org={org} />}</OrgFrame>;
}
