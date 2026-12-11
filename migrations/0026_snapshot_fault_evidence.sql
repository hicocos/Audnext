-- v25 archived ambiguous observations. The active rows left on that ledger
-- are backed by a verified installation or by an invalid file seen by v25.
-- Keep both forms of evidence even when installation history is still NULL.
ALTER TABLE version_snapshot_faults ADD COLUMN evidence text;

UPDATE version_snapshot_faults f
SET evidence=CASE WHEN c.snapshot_installed IS TRUE THEN 'verified_installation' ELSE 'invalid_snapshot' END
FROM media_contents c
WHERE (f.sha256,f.size_bytes)=(c.sha256,c.size_bytes);

ALTER TABLE version_snapshot_faults ALTER COLUMN evidence SET NOT NULL,
    ADD CONSTRAINT version_snapshot_fault_evidence CHECK (evidence IN ('verified_installation','invalid_snapshot'));
