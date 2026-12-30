---
title: Output styles
description: Change how the manthan agent writes its answers.
sidebar:
  order: 12
---

An output style adds instructions to the model's system prompt about how to answer. Three are
built in:

| Style | What it does |
|---|---|
| `default` | the agent's usual answers (nothing added) |
| `concise` | short answers, results first |
| `explanatory` | explains choices and trade-offs while working |

Choose one with `outputStyle` in a [settings file](../settings/), or with `/output-style <name>`,
which writes it to `<project>/.manthan/settings.local.json`. `/output-style` lists the styles
with the current one marked. A style chosen with `/output-style` applies from the next reply in the
same session (a subagent keeps the style it started with). The style in use is shown in the status line
(`style explanatory`).

## Your own styles

A Markdown file whose text is the instructions:

- `<project>/.manthan/output-styles/<name>.md`
- `~/.manthan/output-styles/<name>.md`
- each enabled [plugin](../plugins/)'s `output-styles/`, named `<plugin>:<name>`

```markdown
---
name: reviewer
description: Answers like a careful code reviewer
---
Point out risks first. Quote the lines you mean. Keep praise short.
```

`name` defaults to the file's name. The built-in names cannot be replaced.
