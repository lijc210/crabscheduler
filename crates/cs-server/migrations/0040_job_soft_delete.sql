-- Soft-delete jobs so the execution history survives the deletion.
--
-- Deleting a job stops it from being scheduled immediately (the scheduler and
-- every job query filter on `deleted_at IS NULL`), but the `jobs` row stays as
-- the parent of `job_runs`, so past runs and their logs remain readable.
--
-- The row is kept rather than orphaned on purpose: `job_runs.job_id` is a
-- foreign key and every run listing joins it to resolve the job name. Truly
-- removing the row would require dropping that join and would break run lookup.
ALTER TABLE jobs ADD COLUMN deleted_at TEXT;

-- Job listings filter on this column; the partial index keeps it small.
CREATE INDEX idx_jobs_deleted_at ON jobs (deleted_at);
