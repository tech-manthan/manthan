// A project: its chats, custom instructions, shared files, and who can see it.
import { useEffect, useRef, useState } from 'react';
import { Link, useNavigate, useParams } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { FileText, Folder, Menu as MenuIcon, Plus, Trash2, X } from 'lucide-react';
import { ep, upload } from '../lib/api/endpoints';
import { ApiError } from '../lib/api/client';
import { qk } from '../lib/query';
import { useFlags } from '../app/data';
import { useShell } from '../app/Shell';

function FileRow({ id, onRemove }: { id: string; onRemove: () => void }) {
  const file = useQuery({ queryKey: qk.file(id), queryFn: () => ep.file(id), retry: false });
  return (
    <div className="lrow">
      <FileText size={15} className="mu" />
      <span className="grow ellipsis">{file.data?.filename ?? (file.isError ? 'File no longer available' : '…')}</span>
      <button type="button" className="ib sm" aria-label={`Remove ${file.data?.filename ?? 'file'}`} onClick={onRemove}>
        <X size={14} />
      </button>
    </div>
  );
}

export function ProjectPage() {
  const { projectId } = useParams({ from: '/shell/p/$projectId' });
  const shell = useShell();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const flags = useFlags();
  const project = useQuery({ queryKey: qk.project(projectId), queryFn: () => ep.project(projectId) });
  const chats = useQuery({ queryKey: qk.chats({ project: projectId }), queryFn: () => ep.chats({ project_id: projectId }) });
  const [name, setName] = useState('');
  const [editing, setEditing] = useState(false);
  const [instructions, setInstructions] = useState('');
  const [fileError, setFileError] = useState<string | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  useEffect(() => {
    setName(project.data?.name ?? '');
    setInstructions(project.data?.instructions ?? '');
  }, [project.data?.name, project.data?.instructions]);
  const refresh = (): void => {
    void qc.invalidateQueries({ queryKey: qk.project(projectId) });
    void qc.invalidateQueries({ queryKey: qk.projects });
  };
  const update = useMutation({ mutationFn: (b: Parameters<typeof ep.updateProject>[1]) => ep.updateProject(projectId, b), onSuccess: refresh });
  const remove = useMutation({
    mutationFn: () => ep.deleteProject(projectId),
    onSuccess: () => {
      refresh();
      void navigate({ to: '/' });
    },
  });
  const removeFile = useMutation({ mutationFn: (f: string) => ep.removeProjectFile(projectId, f), onSuccess: refresh });
  const addFiles = async (files: FileList | null): Promise<void> => {
    setFileError(null);
    for (const f of Array.from(files ?? [])) {
      try {
        const obj = await upload(f);
        await ep.addProjectFile(projectId, obj.id);
      } catch (e) {
        setFileError(e instanceof ApiError ? e.message : `${f.name} could not be added.`);
      }
    }
    refresh();
  };
  if (project.isError) {
    return (
      <div className="scroll">
        <div className="col760 page">
          <p className="notice err">This project does not exist, or you can no longer open it.</p>
        </div>
      </div>
    );
  }
  const p = project.data;
  return (
    <>
      <div className="ctop">
        <button type="button" className="ib phone-only" aria-label="Open the menu" onClick={shell.openMenu}>
          <MenuIcon size={18} />
        </button>
        <Folder size={18} className="mu" />
        <form
          className="grow"
          onSubmit={(e) => {
            e.preventDefault();
            if (name.trim() && name !== p?.name) update.mutate({ name: name.trim() });
          }}
        >
          <input
            className="field"
            style={{ border: 0, fontWeight: 600, fontSize: 16, padding: '4px 6px' }}
            aria-label="Project name"
            value={name}
            maxLength={100}
            onChange={(e) => setName(e.target.value)}
            onBlur={() => name.trim() && name !== p?.name && update.mutate({ name: name.trim() })}
          />
        </form>
        <Link to="/" search={{ project: projectId }} className="btn pri">
          <Plus size={15} />
          New chat in project
        </Link>
      </div>
      <div className="scroll">
        <div className="col760 page">
          <section className="panel" aria-labelledby="pc">
            <h2 id="pc">Chats in this project</h2>
            {(chats.data?.data ?? []).length === 0 ? <div className="empty">No chats yet. Start one with New chat in project.</div> : null}
            {(chats.data?.data ?? []).map((c) => (
              <Link key={c.id} to="/c/$chatId" params={{ chatId: c.id }} className="lrow" style={{ textDecoration: 'none' }}>
                <span className="grow ellipsis">{c.title || 'New chat'}</span>
                <span className="mu" style={{ fontSize: 12 }}>
                  {new Date(c.updated_at * 1000).toLocaleDateString()}
                </span>
              </Link>
            ))}
          </section>
          <section className="panel" aria-labelledby="pi">
            <div className="row">
              <h2 id="pi" className="grow">
                Custom instructions
              </h2>
              {!editing ? (
                <button type="button" className="btn sm" onClick={() => setEditing(true)}>
                  Edit
                </button>
              ) : null}
            </div>
            {editing ? (
              <>
                <textarea className="field" aria-label="Project instructions" value={instructions} maxLength={8000} onChange={(e) => setInstructions(e.target.value)} />
                <div className="row" style={{ marginTop: 8, justifyContent: 'flex-end' }}>
                  <button type="button" className="btn sm" onClick={() => setEditing(false)}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="btn sm pri"
                    onClick={() => {
                      setEditing(false);
                      update.mutate({ instructions });
                    }}
                  >
                    Save
                  </button>
                </div>
              </>
            ) : (
              <p className={p?.instructions ? '' : 'mu'} style={{ whiteSpace: 'pre-wrap' }}>
                {p?.instructions || 'Every chat in this project gets these instructions. None yet.'}
              </p>
            )}
          </section>
          <section className="panel" aria-labelledby="pf">
            <div className="row">
              <h2 id="pf" className="grow">
                Shared files
              </h2>
              {flags.on('chat.uploads.enabled') ? (
                <>
                  <input ref={fileInput} type="file" multiple hidden onChange={(e) => {
                    void addFiles(e.target.files);
                    e.target.value = '';
                  }} />
                  <button type="button" className="btn sm" onClick={() => fileInput.current?.click()}>
                    <Plus size={14} />
                    Add files
                  </button>
                </>
              ) : null}
            </div>
            <p className="mu">The text of these files goes with every chat in this project.</p>
            {(p?.file_ids ?? []).length === 0 ? <div className="empty">No files yet.</div> : null}
            {(p?.file_ids ?? []).map((f) => (
              <FileRow key={f} id={f} onRemove={() => removeFile.mutate(f)} />
            ))}
            {fileError ? <p className="notice err">{fileError}</p> : null}
          </section>
          <section className="panel" aria-labelledby="pw">
            <h2 id="pw">Who can see this project</h2>
            <p className="mu">
              {p?.org_id
                ? 'You, and the owners and admins of your organisation. It belongs to the organisation, also if you leave it.'
                : 'Only you.'}
            </p>
          </section>
          <div>
            <button type="button" className="btn danger" onClick={() => window.confirm('Delete this project? Its chats stay, outside any project.') && remove.mutate()}>
              <Trash2 size={15} />
              Delete project
            </button>
          </div>
        </div>
      </div>
    </>
  );
}
