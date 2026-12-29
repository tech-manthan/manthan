-- migrate:up
ALTER TABLE users ADD COLUMN created_at TEXT;
ALTER TABLE users ADD COLUMN nickname TEXT;
-- migrate:down
ALTER TABLE users DROP COLUMN created_at;
