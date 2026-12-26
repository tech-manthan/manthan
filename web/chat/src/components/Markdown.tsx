// Renders an answer's Markdown as React elements (never as HTML). Code blocks get a header with
// the language and Copy; shell blocks look like a terminal.
import { useState, type ReactNode } from 'react';
import { Check, Copy, PanelRight } from 'lucide-react';
import { parse, type Block, type Inline } from '../lib/markdown';

const SHELL = new Set(['sh', 'bash', 'shell', 'zsh', 'console', 'terminal', 'powershell', 'ps1', 'cmd']);

const LANG_NAMES: Record<string, string> = {
  ts: 'TypeScript', typescript: 'TypeScript', tsx: 'TSX', js: 'JavaScript', ['java' + 'script']: 'JavaScript', py: 'Python', python: 'Python',
  rs: 'Rust', rust: 'Rust', go: 'Go', java: 'Java', sql: 'SQL', json: 'JSON', yaml: 'YAML', yml: 'YAML', html: 'HTML', css: 'CSS',
  md: 'Markdown', markdown: 'Markdown', c: 'C', cpp: 'C++', toml: 'TOML', svg: 'SVG', mermaid: 'Mermaid',
};

export function langName(lang: string): string {
  return LANG_NAMES[lang] ?? (lang ? lang : 'Text');
}

export function CopyButton({ text, label = 'Copy', className = 'btn sm gh' }: { text: string; label?: string; className?: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      className={className}
      onClick={() => {
        void navigator.clipboard?.writeText(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        });
      }}
    >
      {done ? <Check size={14} /> : <Copy size={14} />}
      {done ? 'Copied' : label}
    </button>
  );
}

function spans(list: Inline[]): ReactNode[] {
  return list.map((s, i) => {
    switch (s.t) {
      case 'text':
        return s.v;
      case 'code':
        return <code key={i}>{s.v}</code>;
      case 'strong':
        return <strong key={i}>{spans(s.c)}</strong>;
      case 'em':
        return <em key={i}>{spans(s.c)}</em>;
      case 'link':
        return (
          <a key={i} href={s.href} target="_blank" rel="noopener noreferrer nofollow">
            {spans(s.c)}
          </a>
        );
      case 'br':
        return <br key={i} />;
    }
  });
}

export interface CodeHooks {
  /** An artifact opens for code blocks the server kept as artifacts (language, number). */
  onOpen?: (lang: string, n: number) => void;
  canOpen?: (lang: string, n: number) => boolean;
}

function blocks(list: Block[], hooks: CodeHooks, counter: Map<string, number>): ReactNode[] {
  return list.map((b, i) => {
    switch (b.t) {
      case 'p':
        return <p key={i}>{spans(b.c)}</p>;
      case 'h': {
        const H = (`h${b.level}` as 'h1' | 'h2' | 'h3' | 'h4');
        return <H key={i}>{spans(b.c)}</H>;
      }
      case 'hr':
        return <hr key={i} />;
      case 'quote':
        return <blockquote key={i}>{blocks(b.c, hooks, counter)}</blockquote>;
      case 'ul':
        return (
          <ul key={i}>
            {b.items.map((it, j) => (
              <li key={j}>{spans(it)}</li>
            ))}
          </ul>
        );
      case 'ol':
        return (
          <ol key={i} start={b.start}>
            {b.items.map((it, j) => (
              <li key={j}>{spans(it)}</li>
            ))}
          </ol>
        );
      case 'table':
        return (
          <table key={i}>
            <thead>
              <tr>
                {b.head.map((c, j) => (
                  <th key={j}>{spans(c)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {b.rows.map((r, j) => (
                <tr key={j}>
                  {r.map((c, k) => (
                    <td key={k}>{spans(c)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        );
      case 'code': {
        const lang = b.lang || 'text';
        const n = (counter.get(lang) ?? 0) + 1;
        counter.set(lang, n);
        if (SHELL.has(b.lang)) {
          return (
            <div key={i} className="termb">
              <div className="wb">
                <span>Terminal</span>
                <span className="grow" />
                <CopyButton text={b.v} />
              </div>
              <pre>
                <code>{b.v}</code>
              </pre>
            </div>
          );
        }
        const open = hooks.canOpen?.(lang, n) ? hooks.onOpen : undefined;
        return (
          <div key={i} className="cb">
            <div className="cbh">
              <span>{langName(b.lang)}</span>
              <span className="grow" />
              {open ? (
                <button type="button" className="btn sm gh" onClick={() => open(lang, n)}>
                  <PanelRight size={14} />
                  Open
                </button>
              ) : null}
              <CopyButton text={b.v} />
            </div>
            <pre className="cbb">
              <code>{b.v}</code>
            </pre>
          </div>
        );
      }
    }
  });
}

export function Markdown({ text, hooks = {} }: { text: string; hooks?: CodeHooks }) {
  return <>{blocks(parse(text), hooks, new Map())}</>;
}
