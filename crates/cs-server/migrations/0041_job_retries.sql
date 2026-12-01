-- Automatic retries for failed or timed-out runs.
--
-- `retry_policy` is a JSON object shared by standalone jobs and the internal
-- job rows used by workflow steps. A queued retry carries `retry_at`, allowing
-- the lease query to leave it parked until its delay has elapsed.
ALTER TABLE jobs ADD COLUMN retry_policy TEXT;
ALTER TABLE job_runs ADD COLUMN retry_at TEXT;

CREATE INDEX idx_job_runs_retry ON job_runs (retry_at)
    WHERE status = 'queued';

-- A workflow step may now own several attempts. The step's `job_run_id` points
-- at the current attempt; older attempts stay linked for history.
DROP INDEX IF EXISTS idx_job_runs_workflow_step;
CREATE INDEX idx_job_runs_workflow_step
    ON job_runs (workflow_step_run_id) WHERE workflow_step_run_id IS NOT NULL;
