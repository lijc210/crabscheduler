-- The server copies the old text to files before clearing these legacy columns.
ALTER TABLE job_runs ADD COLUMN log_hash TEXT;
ALTER TABLE job_runs ADD COLUMN lease_expired INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_job_runs_legacy_logs ON job_runs (id)
WHERE output IS NOT NULL OR error IS NOT NULL;
