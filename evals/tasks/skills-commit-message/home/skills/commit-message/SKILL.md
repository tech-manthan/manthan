---
name: commit-message
description: The team's rules for git commit messages. Use whenever writing a commit message.
---

# Commit messages

Format:

```
<type>(<scope>): <summary>

<body>

Refs: <ticket>
```

- `type` is one of feat, fix, refactor, docs, test, chore. `scope` is the top folder or module
  changed, without `src/` (`src/cart.py` → `cart`).
- The summary is lower case, imperative ("apply", not "applied"), at most 50 characters, no
  full stop.
- The body says why, wrapped at 72 characters.
- The last line is `Refs: none` when no ticket is known.
