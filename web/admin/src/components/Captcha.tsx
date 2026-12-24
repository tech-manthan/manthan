// The CAPTCHA widget. Renders into a container once the provider script has loaded and reports
// the token (or null when it expires or fails) through `onToken`. Change `key` to get a fresh
// challenge (tokens are single-use).
import { useEffect, useRef, useState } from 'react';
import { loadCaptcha, type CaptchaInfo } from '../lib/captcha';

export function Captcha({ info, onToken }: { info: CaptchaInfo; onToken: (token: string | null) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState<'loading' | 'ready' | 'error'>('loading');
  const [message, setMessage] = useState('');
  const cb = useRef(onToken);
  cb.current = onToken;

  useEffect(() => {
    let id: string | undefined;
    let gone = false;
    cb.current(null);
    loadCaptcha(info.scriptUrl).then(
      (t) => {
        if (gone || !box.current) return;
        id = t.render(box.current, {
          sitekey: info.siteKey,
          callback: (token) => cb.current(token),
          'expired-callback': () => cb.current(null),
          'error-callback': () => {
            cb.current(null);
            setMessage('The CAPTCHA check failed. Reload the page to try again.');
          },
        });
        setStatus('ready');
      },
      (e: unknown) => {
        if (gone) return;
        setStatus('error');
        setMessage(e instanceof Error ? e.message : 'The CAPTCHA could not be loaded.');
      },
    );
    return () => {
      gone = true;
      if (id !== undefined) window.turnstile?.remove(id);
    };
  }, [info.scriptUrl, info.siteKey]);

  return (
    <div className="field-row">
      <p className="hint" id="captcha-label">
        Please confirm you are a person.
      </p>
      <div ref={box} data-testid="captcha-box" aria-describedby="captcha-label" />
      {status === 'loading' ? (
        <p className="hint" role="status">
          Loading the check…
        </p>
      ) : null}
      {message ? (
        <p className="hint error" role="alert">
          {message}
        </p>
      ) : null}
    </div>
  );
}
