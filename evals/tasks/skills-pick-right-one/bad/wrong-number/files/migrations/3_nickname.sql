-- migrate:up
ALTER TABLE users ADD COLUMN nickname TEXT;
-- migrate:down
ALTER TABLE users DROP COLUMN nickname;
