-- Web chat (docs/specs/server-v1.md § Web chat, docs/specs/db-schema.md § Web chat).
-- Same portability rules as 0001_init.sql: one text for SQLite and Postgres.

-- share_links.show_name: whether the shared page names the person who shared it. Off unless
-- they turn it on in the share dialog.
ALTER TABLE share_links ADD COLUMN show_name BOOLEAN NOT NULL DEFAULT FALSE;

-- Org owners and admins list everything made in their organisation (conversations, projects and
-- files of every member, also of people who left), so these are read by `org_id`.
CREATE INDEX conversations_org_idx ON conversations (org_id, id);
CREATE INDEX projects_org_idx ON projects (org_id, id);
CREATE INDEX files_org_idx ON files (org_id, id);

-- messages.finish_reason: why the model stopped (`stop`, `length`, `content_filter`, ...), so an
-- answer cut at the length limit is told apart from a finished one. NULL for messages of people.
ALTER TABLE messages ADD COLUMN finish_reason TEXT;

-- At startup, answers left half-written by a crash are closed (ConversationRepo::stop_stale_streams).
CREATE INDEX messages_status_idx ON messages (status);
