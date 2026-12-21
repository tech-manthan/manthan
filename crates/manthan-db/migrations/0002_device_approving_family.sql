-- device_codes.approved_family_id: the session family that approved the code (NULL when denied,
-- pending or approved before this migration). DeviceCodeRepo::consume refuses the code once that
-- family is revoked, or once any session of the user is revoked at or after decided_at, so the
-- check holds across processes and restarts. No foreign key: sessions are pruned on their own
-- schedule, and a pruned family can only belong to an expired approval.
ALTER TABLE device_codes ADD COLUMN approved_family_id TEXT
    CHECK (approved_family_id IS NULL OR approved_family_id <> '');
