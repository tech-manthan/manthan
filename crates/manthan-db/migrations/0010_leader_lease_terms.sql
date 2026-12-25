-- Cluster mode: a term per background-job lease.
--
-- `term` grows by one every time another replica takes a job's lease, so a step that was started
-- under an older term can tell that it no longer leads (a fencing token). The holder that renews
-- or takes back its own lease keeps its term.
ALTER TABLE leader_leases ADD COLUMN term BIGINT NOT NULL DEFAULT 0 CHECK (term >= 0);
