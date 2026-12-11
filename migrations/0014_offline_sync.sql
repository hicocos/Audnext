ALTER TABLE playback_branch_progress ADD COLUMN branch_mode text NOT NULL DEFAULT 'progress'
    CHECK (branch_mode IN ('progress', 'history_only'));

-- Legacy receipts contain the exact time used for history in the same commit.
ALTER TABLE playback_conflicts ADD COLUMN committed_at timestamptz;
UPDATE playback_conflicts c SET committed_at=(b.response->>'committed_at')::timestamptz
FROM playback_batches b WHERE (b.user_id,b.batch_id)=(c.user_id,c.batch_id);
ALTER TABLE playback_conflicts ALTER COLUMN committed_at SET NOT NULL;
CREATE INDEX playback_conflicts_page ON playback_conflicts (user_id, committed_at DESC, conflict_id DESC);

-- Earlier non-listen events stored only the content digest. Their positions
-- cannot be reconstructed, but all new events retain the original coordinate.
ALTER TABLE playback_events ADD COLUMN position jsonb;
UPDATE playback_events SET position=entry->'position' WHERE entry IS NOT NULL;

CREATE INDEX scan_jobs_download_archives ON scan_jobs (version_id, ended_at DESC, job_id DESC)
    WHERE mode='mp4' AND state='succeeded';
