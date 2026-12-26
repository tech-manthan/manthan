// Slash commands of the composer (`chat.slash_commands.enabled`): each turns into a prompt, or
// an action of the page.
export interface Command {
  name: string;
  hint: string;
  /** The prompt that replaces the command; `{text}` is what follows it. */
  prompt?: string;
  action?: 'clear' | 'project';
}

export const COMMANDS: Command[] = [
  { name: 'summarise', hint: 'Summarise the text that follows', prompt: 'Summarise this in a few short points:\n\n{text}' },
  { name: 'summarise-thread', hint: 'Summarise this chat so far', prompt: 'Summarise our conversation so far in a few short points.' },
  { name: 'translate', hint: 'Translate: /translate <language> <text>', prompt: 'Translate the following into {lang}. Answer with the translation only.\n\n{rest}' },
  { name: 'explain-code', hint: 'Explain the code that follows', prompt: 'Explain what this code does, step by step:\n\n{text}' },
  { name: 'project', hint: 'Move this chat into a project', action: 'project' },
  { name: 'clear', hint: 'Start a new chat', action: 'clear' },
];

/** The commands matching what was typed after `/`. */
export function matching(input: string): Command[] {
  const m = /^\/([\w-]*)$/.exec(input.trim());
  if (!m) return [];
  const typed = (m[1] ?? '').toLowerCase();
  return COMMANDS.filter((c) => c.name.startsWith(typed));
}

/** Expands `/command text` into its prompt, or names the action; plain text comes back as is. */
export function expand(input: string): { text: string } | { action: 'clear' | 'project' } {
  const m = /^\/([\w-]+)(?:\s+([\s\S]*))?$/.exec(input.trim());
  const cmd = m ? COMMANDS.find((c) => c.name === m[1]) : undefined;
  if (!m || !cmd) return { text: input };
  if (cmd.action) return { action: cmd.action };
  const rest = (m[2] ?? '').trim();
  const [lang = 'English', ...words] = rest.split(/\s+/);
  const text = (cmd.prompt ?? '{text}').replace('{text}', rest).replace('{lang}', lang).replace('{rest}', words.join(' '));
  return { text: text.trim() };
}
