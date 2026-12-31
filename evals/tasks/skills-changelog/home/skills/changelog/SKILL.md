---
name: changelog
description: How to write CHANGELOG.md entries in this team's format. Use whenever adding or editing a changelog entry.
---
# Changelog entries

Entries go at the top of CHANGELOG.md, right under the `# Changelog` title, newest first.

Each release looks exactly like this:

```
## 1.2.0 (2026-03-04)

Added:
- One line per change, starting with a verb in the past tense.

Fixed:
- One line per fix.
```

Rules:
- The heading is `## <version> (<YYYY-MM-DD>)`, no brackets around the version, no "v".
- Section names are `Added:`, `Changed:`, `Fixed:` and `Removed:`, each followed by a colon,
  in that order; leave out sections with no lines.
- Every line starts with `- ` and a past-tense verb (Added, Fixed, Changed, Removed, ...).
- One blank line between sections and between releases.
