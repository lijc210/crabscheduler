-- Task groups organise standalone jobs in the console.
--
-- A group is a first-class entity so it can be renamed or deleted without
-- rewriting every job, and so an empty group can exist before tasks move in.
-- `jobs.group_id` stays nullable: NULL means "ungrouped" and keeps every
-- existing job valid without a backfill.
CREATE TABLE IF NOT EXISTS job_groups (
    id         TEXT PRIMARY KEY NOT NULL,
    name       TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Group names are unique ignoring ASCII case, so `Ops` and `ops` cannot split.
CREATE UNIQUE INDEX IF NOT EXISTS idx_job_groups_name ON job_groups (name COLLATE NOCASE);

ALTER TABLE jobs ADD COLUMN group_id TEXT REFERENCES job_groups (id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_jobs_group_id ON jobs (group_id);
