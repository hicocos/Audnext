-- Progress batches and playback commands hold different rows through WAL commit.
CREATE TABLE playback_branch_progress (
    session_id uuid PRIMARY KEY REFERENCES playback_sessions,
    base_revision bigint NOT NULL,
    last_position jsonb NOT NULL,
    next_sequence bigint NOT NULL DEFAULT 1,
    conflict_id uuid
);

INSERT INTO playback_branch_progress (session_id,base_revision,last_position,next_sequence,conflict_id)
SELECT session_id,base_revision,last_position,next_sequence,conflict_id FROM playback_sessions;

ALTER TABLE playback_sessions
    DROP COLUMN base_revision,
    DROP COLUMN last_position,
    DROP COLUMN next_sequence,
    DROP COLUMN conflict_id;
