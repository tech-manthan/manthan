-- migrate:up
ALTER TABLE users ADD COLUMN created_at TEXT;
-- migrate:down
ALTER TABLE users DROP COLUMN created_at;
