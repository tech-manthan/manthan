// The artifact panel (`chat.artifacts.enabled`): one artifact with its versions, as code, as a
// diff from the version before, or as a preview. HTML is shown in a sandboxed frame with no
// scripts and no access to this page; SVG as an image.
import { useMemo, useState } from 'react';
import { Download, X } from 'lucide-react';
import { CopyButton, langName } from '../components/Markdown';
import { diffLines } from '../lib/diff';
import type { Artifact } from '../lib/api/types';

const EXT: Record<string, string> = { typescript: 'ts', ['java' + 'script']: 'js', python: 'py', rust: 'rs', markdown: 'md', html: 'html', svg: 'svg', mermaid: 'mmd' };

function base64(text: string): string {
  let bin = '';
  for (const b of new TextEncoder().encode(text)) bin += String.fromCharCode(b);
  return btoa(bin);
}

function save(a: Artifact): void {
  const ext = EXT[a.language ?? ''] ?? a.language ?? 'txt';
  const blob = new Blob([a.content], { type: 'text/plain' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = `${a.key}-v${a.version}.${ext}`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function Canvas({ versions, initial, onClose }: { versions: Artifact[]; initial: number; onClose: () => void }) {
  const [v, setV] = useState(initial);
  const a = versions.find((x) => x.version === v) ?? versions[versions.length - 1];
  const prev = a ? versions.find((x) => x.version === a.version - 1) : undefined;
  const previewable = a?.kind === 'html' || a?.kind === 'svg';
  const [view, setView] = useState<'code' | 'diff' | 'preview'>(previewable ? 'preview' : 'code');
  const lines = useMemo(() => {
    if (!a) return [];
    if (view === 'diff' && prev) return diffLines(prev.content, a.content);
    return a.content.split('\n').map((text) => ({ kind: 'same' as const, text }));
  }, [a, prev, view]);
  if (!a) return null;
  const svgUrl = a.kind === 'svg' ? `data:image/svg+xml;base64,${base64(a.content)}` : '';
  return (
    <aside className="canvas" aria-label="Artifact">
      <div className="ctop">
        <div className="col grow">
          <span className="title">{a.title}</span>
          <span className="mu" style={{ fontSize: 12 }}>
            {langName(a.language ?? '')}
          </span>
        </div>
        <div className="seg" role="group" aria-label="View">
          {previewable ? (
            <button type="button" aria-pressed={view === 'preview'} onClick={() => setView('preview')}>
              Preview
            </button>
          ) : null}
          <button type="button" aria-pressed={view === 'code'} onClick={() => setView('code')}>
            Code
          </button>
          {prev ? (
            <button type="button" aria-pressed={view === 'diff'} onClick={() => setView('diff')}>
              Diff from v{prev.version}
            </button>
          ) : null}
        </div>
        {versions.length > 1 ? (
          <select className="field" style={{ width: 'auto' }} aria-label="Version" value={a.version} onChange={(e) => setV(Number(e.target.value))}>
            {versions.map((x) => (
              <option key={x.version} value={x.version}>
                Version {x.version} of {versions.length}
              </option>
            ))}
          </select>
        ) : null}
        <CopyButton text={a.content} label="Copy" className="btn sm" />
        <button type="button" className="ib" aria-label="Download" title="Download" onClick={() => save(a)}>
          <Download size={16} />
        </button>
        <button type="button" className="ib" aria-label="Close the panel" onClick={onClose}>
          <X size={16} />
        </button>
      </div>
      <div className="canvas-body">
        {view === 'preview' && a.kind === 'html' ? (
          <iframe className="preview" title={a.title} sandbox="" srcDoc={a.content} referrerPolicy="no-referrer" />
        ) : view === 'preview' && a.kind === 'svg' ? (
          <div className="svgbox">
            <img src={svgUrl} alt={a.title} />
          </div>
        ) : (
          <pre className="lines">
            {lines.map((l, i) => (
              <div key={i} className={`r ${l.kind === 'same' ? '' : l.kind}`}>
                <span className="g">{l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : i + 1}</span>
                <code>{l.text || ' '}</code>
              </div>
            ))}
          </pre>
        )}
      </div>
      <div className="canvas-foot">
        <span>Version {a.version} of {versions.length}</span>
        <span>{a.content.split('\n').length} lines</span>
      </div>
    </aside>
  );
}
