// "Report": tell the admins about a message, a shared chat or a person. The admins see what was
// reported, the reason and the note; the reported person is not told who reported them.
import { useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { Dialog } from '../components/Dialog';
import { ep } from '../lib/api/endpoints';
import { ApiError } from '../lib/api/client';
import type { ReportReason, ReportTarget } from '../lib/api/types';

/** Longest note, as the server allows. */
export const MAX_DETAILS = 2000;

const REASONS: [ReportReason, string][] = [
  ['spam', 'Spam or scams'],
  ['harassment', 'Harassment or hate'],
  ['sexual', 'Sexual content'],
  ['illegal', 'Illegal content'],
  ['other', 'Something else'],
];

const WHAT: Record<ReportTarget, string> = {
  message: 'this message',
  share_link: 'this shared chat',
  conversation: 'this chat',
  user: 'this person',
};

/** Words for a refused report. */
export function reportError(e: unknown): string {
  if (e instanceof ApiError) {
    if (e.status === 429) return 'You have sent as many reports as allowed today. Try again tomorrow.';
    if (e.status === 404) return 'This can no longer be reported: it was deleted.';
    if (e.code === 'feature_disabled') return 'Reporting is turned off on this server.';
    return e.message;
  }
  return 'The report could not be sent. Try again.';
}

export function ReportDialog({ kind, id, onClose }: { kind: ReportTarget; id: string; onClose: () => void }) {
  const [reason, setReason] = useState<ReportReason>('spam');
  const [details, setDetails] = useState('');
  const send = useMutation({
    mutationFn: () => ep.report({ target_kind: kind, target_id: id, reason, details: details.trim() || undefined }),
  });
  return (
    <Dialog title={`Report ${WHAT[kind]}`} onClose={onClose}>
      {send.isSuccess ? (
        <>
          <p role="status">Thank you. The admins of this server will look at it.</p>
          <div className="row" style={{ justifyContent: 'flex-end' }}>
            <button type="button" className="btn pri" onClick={onClose}>
              Done
            </button>
          </div>
        </>
      ) : (
        <form
          className="col"
          style={{ gap: 12 }}
          onSubmit={(e) => {
            e.preventDefault();
            send.mutate();
          }}
        >
          <p className="mu" style={{ margin: 0 }}>
            The admins see what you report and your note. The person you report is not told who reported them.
          </p>
          <label className="col" style={{ gap: 4 }}>
            <span className="label">Why</span>
            <select value={reason} onChange={(e) => setReason(e.target.value as ReportReason)}>
              {REASONS.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          <label className="col" style={{ gap: 4 }}>
            <span className="label">Anything the admins should know (optional)</span>
            <textarea rows={3} maxLength={MAX_DETAILS} value={details} onChange={(e) => setDetails(e.target.value)} />
          </label>
          {send.isError ? (
            <p className="notice err" role="alert">
              {reportError(send.error)}
            </p>
          ) : null}
          <div className="row" style={{ justifyContent: 'flex-end', gap: 8 }}>
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="btn pri" disabled={send.isPending}>
              Send report
            </button>
          </div>
        </form>
      )}
    </Dialog>
  );
}
