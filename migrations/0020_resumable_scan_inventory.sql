ALTER TABLE library_roots ADD COLUMN scan_coverage text NOT NULL DEFAULT 'unknown'
    CHECK (scan_coverage IN ('unknown','complete','interrupted'));

-- v19 recorded any interrupted traversal as offline. Restore the last
-- observed reachability where older full-run evidence supports that value.
WITH latest AS (
    SELECT DISTINCT ON (r.root_id) r.root_id,r.state
    FROM scan_runs r JOIN scan_jobs j USING(job_id)
    WHERE j.target_item_id IS NULL AND r.state <> 'enumerating'
    ORDER BY r.root_id,r.generation DESC
)
UPDATE library_roots r SET scan_coverage=CASE WHEN l.state='complete' THEN 'complete' ELSE 'interrupted' END,
    availability=CASE WHEN l.state='interrupted' AND r.availability='offline' THEN coalesce((
        SELECT CASE WHEN history.state='complete' THEN 'online' ELSE 'offline' END
        FROM scan_runs history JOIN scan_jobs j USING(job_id)
        WHERE history.root_id=r.root_id AND j.target_item_id IS NULL AND history.state IN ('complete','offline')
        ORDER BY history.generation DESC LIMIT 1
    ),'unknown') ELSE r.availability END
FROM latest l WHERE r.root_id=l.root_id;

UPDATE libraries l SET availability=rollup.availability FROM (
   SELECT library_id,CASE WHEN bool_and(availability='online') THEN 'online'
       WHEN bool_and(availability='offline') THEN 'offline'
       WHEN bool_and(availability='unknown') THEN 'unknown' ELSE 'degraded' END AS availability
   FROM library_roots GROUP BY library_id
) rollup WHERE rollup.library_id=l.library_id AND rollup.availability<>l.availability;

CREATE TABLE scan_inventory_work (
    job_id uuid NOT NULL REFERENCES scan_jobs ON DELETE CASCADE,
    root_id uuid NOT NULL REFERENCES library_roots ON DELETE CASCADE,
    entries integer NOT NULL DEFAULT 0 CHECK (entries >= 0),
    slices integer NOT NULL DEFAULT 0 CHECK (slices >= 0),
    PRIMARY KEY (job_id,root_id)
);

CREATE TABLE scan_inventory_dirs (
    dir_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    parent_id bigint REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    name text NOT NULL COLLATE "C",
    path text NOT NULL,
    depth smallint NOT NULL CHECK (depth BETWEEN 0 AND 48),
    stamp text,
    cursor bigint NOT NULL DEFAULT 0,
    entries integer NOT NULL DEFAULT 0 CHECK (entries >= 0),
    done boolean NOT NULL DEFAULT false,
    epoch integer NOT NULL DEFAULT 1,
    seen_epoch integer NOT NULL DEFAULT 0,
    FOREIGN KEY (job_id,root_id) REFERENCES scan_inventory_work ON DELETE CASCADE,
    UNIQUE (parent_id,name)
);
CREATE UNIQUE INDEX scan_inventory_root_dir ON scan_inventory_dirs(job_id,root_id) WHERE parent_id IS NULL;
CREATE INDEX scan_inventory_dirs_page ON scan_inventory_dirs(job_id,root_id,dir_id);
CREATE INDEX scan_inventory_dirs_pending ON scan_inventory_dirs(job_id,root_id,dir_id) WHERE NOT done;

CREATE TABLE scan_inventory_tracks (
    dir_id bigint NOT NULL REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    name text NOT NULL COLLATE "C",
    PRIMARY KEY (dir_id,name)
);

CREATE TABLE scan_inventory_groups (
    group_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    group_path text NOT NULL,
    dir_id bigint NOT NULL REFERENCES scan_inventory_dirs ON DELETE CASCADE,
    leaf_name text,
    path_hash bytea NOT NULL,
    staged boolean NOT NULL DEFAULT false,
    move_identity bytea,
    origin_id uuid REFERENCES scan_locations,
    evidence jsonb,
    ordered_files jsonb,
    FOREIGN KEY (job_id,root_id) REFERENCES scan_inventory_work ON DELETE CASCADE,
    UNIQUE (job_id,root_id,path_hash)
);
CREATE INDEX scan_inventory_groups_page ON scan_inventory_groups(job_id,root_id,group_id);
CREATE INDEX scan_inventory_groups_dir ON scan_inventory_groups(dir_id);
CREATE INDEX scan_inventory_groups_moves ON scan_inventory_groups(job_id,root_id,move_identity) WHERE origin_id IS NOT NULL;

CREATE TABLE scan_run_files (
    job_id uuid NOT NULL,
    root_id uuid NOT NULL,
    execution_generation bigint NOT NULL,
    path text NOT NULL,
    path_hash bytea NOT NULL,
    state text NOT NULL,
    code text NOT NULL,
    PRIMARY KEY (job_id,root_id,execution_generation,path_hash),
    FOREIGN KEY (job_id,root_id,execution_generation) REFERENCES scan_runs(job_id,root_id,execution_generation) ON DELETE CASCADE
);

ALTER TABLE scan_runs ADD COLUMN reused_entries integer NOT NULL DEFAULT 0 CHECK (reused_entries >= 0),
    ADD COLUMN enumeration_buffer_peak integer NOT NULL DEFAULT 0 CHECK (enumeration_buffer_peak >= 0);
