// "Share this chat": a read-only link up to the last message, for the organisation or for
// anyone with the link. Attached files are never shared; later messages are not shown.
import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link2, Trash2 } from 'lucide-react';
import { Dialog } from '../components/Dialog';
import { CopyButton } from '../components/Markdown';
import { ep } from '../lib/api/endpoints';
import { qk } from '../lib/query';
import { ApiError } from '../lib/api/client';
import type { Conversation, ShareVisibility } from '../lib/api/types';

export function ShareDialog({ chat, orgOn, publicOn, onClose }: { chat: Conversation; orgOn: boolean; publicOn: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const canOrg = orgOn && chat.org_id !== null;
  const [visibility, setVisibility] = useState<ShareVisibility>(canOrg ? 'org' : 'public');
  const [showName, setShowName] = useState(false);
  const [link, setLink] = useState<string | null>(null);
  const shares = useQuery({ queryKey: qk.shares(chat.id), queryFn: () => ep.shares(chat.id) });
  const create = useMutation({
    mutationFn: () => ep.share(chat.id, { visibility, show_name: showName }),
    onSuccess: (s) => {
      setLink(`${window.location.origin}${s.path}`);
      void qc.invalidateQueries({ queryKey: qk.shares(chat.id) });
    },
  });
  const revoke = useMutation({
    mutationFn: (id: string) => ep.revokeShare(id),
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.shares(chat.id) }),
  });
  const live = (shares.data?.data ?? []).filter((s) => s.revoked_at === null);
  return (
    <Dialog title="Share this chat" onClose={onClose}>
      <div role="radiogroup" aria-label="Who can open the link" className="col" style={{ gap: 8 }}>
        <span className="label">Who can open the link</span>
        {canOrg ? (
          <div className="radio" role="radio" tabIndex={0} aria-checked={visibility === 'org'} onClick={() => setVisibility('org')} onKeyDown={(e) => e.key === ' ' && setVisibility('org')}>
            <span className="col">
              <span>People signed in to your organisation</span>
              <span className="mu" style={{ fontSize: 12.5 }}>Members only. Someone who leaves can no longer open it.</span>
            </span>
          </div>
        ) : null}
        {publicOn ? (
          <div className="radio" role="radio" tabIndex={0} aria-checked={visibility === 'public'} onClick={() => setVisibility('public')} onKeyDown={(e) => e.key === ' ' && setVisibility('public')}>
            <span className="col">
              <span>Anyone with the link</span>
              <span className="mu" style={{ fontSize: 12.5 }}>No sign-in needed. Do not share anything private.</span>
            </span>
          </div>
        ) : null}
        {!canOrg && !publicOn ? <p className="notice">Your admin has not turned on sharing for this chat.</p> : null}
      </div>
      <div className="panel" style={{ padding: '4px 14px' }}>
        <div className="lrow">
          <span className="grow">Messages up to now</span>
          <span className="mu">Shared</span>
        </div>
        <div className="lrow">
          <span className="grow">Attached files</span>
          <span className="mu">Never shared</span>
        </div>
        <div className="lrow">
          <span className="grow col">
            <span>Your name</span>
            <span className="mu" style={{ fontSize: 12 }}>Hidden by default</span>
          </span>
          <button type="button" role="switch" className="sw" aria-checked={showName} aria-label="Show your name" onClick={() => setShowName((v) => !v)} />
        </div>
      </div>
      <p className="mu" style={{ margin: 0, fontSize: 12.5 }}>
        Messages you send after making the link are not shared.
      </p>
      {link ? (
        <div className="linkbox">
          <input className="field mono" readOnly value={link} aria-label="Share link" onFocus={(e) => e.target.select()} />
          <CopyButton text={link} label="Copy link" className="btn pri" />
        </div>
      ) : (
        <button type="button" className="btn pri" disabled={(!canOrg && !publicOn) || create.isPending || !chat.current_leaf_id} onClick={() => create.mutate()}>
          <Link2 size={15} />
          Create link
        </button>
      )}
      {create.isError ? <p className="notice err">{create.error instanceof ApiError ? create.error.message : 'The link could not be made.'}</p> : null}
      {link ? <p className="mu" style={{ margin: 0, fontSize: 12.5 }}>The link is shown only now. Copy it before you close this window.</p> : null}
      {live.length ? (
        <div className="col" style={{ gap: 4 }}>
          <span className="label">Links of this chat</span>
          {live.map((s) => (
            <div key={s.id} className="lrow">
              <span className="grow">
                {s.visibility === 'org' ? 'Organisation' : 'Anyone with the link'} · {new Date(s.created_at * 1000).toLocaleDateString()}
              </span>
              <button type="button" className="btn sm danger" onClick={() => revoke.mutate(s.id)}>
                <Trash2 size={14} />
                Delete link
              </button>
            </div>
          ))}
        </div>
      ) : null}
    </Dialog>
  );
}
