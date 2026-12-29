---
title: Skills
description: Folders of instructions and scripts the manthan agent loads only when a task needs them.
sidebar:
  order: 10
---

:::note[Early release]
Skills are off by default. Keys may still change before the first release.
:::

A skill is a folder with a `SKILL.md`: a short description that is always in the model's
instructions, and a body (with any scripts or files next to it) that the model loads only when
a task matches. Many skills cost little context this way.

```toml
[skills]
enabled = true
max_listed = 50                # most skills listed in the model's instructions
max_description_chars = 1024   # longer descriptions are cut in that list
```

## Where skills are found

In this order; on a name clash the first wins:

1. `<project>/.manthan/skills/<name>/SKILL.md`
2. `~/.manthan/skills/<name>/SKILL.md`
3. the `skills/` folder of each enabled [plugin](../plugins/), named `<plugin>:<name>`

`/skills` lists what was found and where from. A `SKILL.md` that cannot be read is skipped with a
warning when the session starts.

## SKILL.md

```markdown
---
name: pdf-forms
description: Fill PDF forms. Use when the user asks to fill or inspect a PDF form.
allowed-tools: ["Bash(python3 scripts/fill.py:*)", "Read"]
license: MIT
metadata: {}
---
# Filling PDF forms

Run `scripts/fill.py <pdf> <json>` from this folder …
```

- `name`: lower-case letters, digits and `-`, at most 64, the same as the folder's name.
- `description`: what it does and when to use it; this is what the model sees until it uses the
  skill.
- `allowed-tools` (optional): [permission rules](../permissions/) that are allowed without
  asking while the skill is in use, until the end of that turn. They never pass a deny rule.
  The rules of an untrusted project's skills are ignored.
- Other keys are errors, so a typo does not pass silently.

## How the model uses a skill

The model calls the `skill` tool with the skill's name. The answer is the body of `SKILL.md`
and the folder it is in, so the model can read the files next to it and run its scripts, each
through the normal permission checks.
