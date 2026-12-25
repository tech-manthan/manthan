-- files: the cleanup job looks for uploads whose `expires_at` has passed
-- (FileRepo::expired, docs/specs/db-schema.md § files). Without this index that is a full scan of
-- every upload each time it runs. Same portability rules as 0001_init.sql.
CREATE INDEX files_expires_idx ON files (expires_at);
