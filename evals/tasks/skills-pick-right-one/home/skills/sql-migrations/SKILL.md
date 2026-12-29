---
name: sql-migrations
description: How to add a database migration in this project. Use whenever the schema changes.
---

# SQL migrations

- One file per change in `migrations/`, named `<NNNN>_<snake_case_summary>.sql` where NNNN is
  the next number after the highest existing one, zero-padded to 4 digits.
- The file starts with the line `-- migrate:up`, then the statements, then a line
  `-- migrate:down` and the statements that undo it.
- Never edit an existing migration.
