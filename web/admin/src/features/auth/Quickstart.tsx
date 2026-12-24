// The code sample on the sign-in panel: the OpenAI Python SDK pointed at this server. The
// address is this page's own origin (never a hard-coded host) and the model is a placeholder.
import { Lamp } from '../../components/ui/lamp';

export function QuickstartFigure() {
  const baseUrl = `${window.location.origin}/v1`;
  return (
    <figure className="term tall-only" aria-label="Example: streaming an answer with the OpenAI Python SDK">
      <div className="term-bar">
        <span className="dots" aria-hidden="true">
          <span />
          <span />
          <span />
        </span>
        <span className="mono">quickstart.py</span>
        <span>Python</span>
      </div>
      <pre className="mono">
        <span className="kw">from</span> openai <span className="kw">import</span> OpenAI{'\n\n'}
        client = OpenAI({'\n'}
        {'    '}base_url=<span className="str">"{baseUrl}"</span>,{'\n'}
        {'    '}api_key=<span className="str">"mk_live_…"</span>,{'\n'}){'\n'}
        <span className="kw">for</span> chunk <span className="kw">in</span> client.chat.completions.create({'\n'}
        {'    '}model=<span className="str">"your-model"</span>, stream=<span className="kw">True</span>,{'\n'}
        {'    '}messages=[{'{'}<span className="str">"role"</span>: <span className="str">"user"</span>, <span className="str">"content"</span>:{' '}
        <span className="str">"Hi"</span>
        {'}'}],{'\n'}): ...
      </pre>
      <div className="term-out mono">
        <span className="em">›</span>
        <span>Hello! How can I help you today?</span>
        <Lamp state="live" small />
      </div>
    </figure>
  );
}
