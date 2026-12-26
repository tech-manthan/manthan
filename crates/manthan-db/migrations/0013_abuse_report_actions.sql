-- Abuse reports: what the admin did when deciding a report, and the indexes the report queue and
-- the per-person daily limit read.
--
-- action: 'none' while open and for a report closed without action (dismissed, or resolved with a
-- note only); 'revoke_share' when the reported share link was revoked; 'disable_user' when the
-- person behind the reported content (or the reported person) was disabled.
-- Same portability rules as 0001_init.sql.
ALTER TABLE abuse_reports ADD COLUMN action TEXT NOT NULL DEFAULT 'none'
    CHECK (action IN ('none', 'revoke_share', 'disable_user'));

CREATE INDEX abuse_reports_reporter_idx ON abuse_reports (reporter_id, created_at);
CREATE INDEX abuse_reports_kind_idx ON abuse_reports (target_kind, status, id);
