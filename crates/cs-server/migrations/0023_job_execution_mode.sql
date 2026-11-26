ALTER TABLE jobs ADD COLUMN execution_mode TEXT NOT NULL DEFAULT 'first_available'
    CHECK (execution_mode IN ('first_available', 'random_one', 'all'));

ALTER TABLE job_runs ADD COLUMN target_agent_id TEXT;
ALTER TABLE job_runs ADD COLUMN trigger_id TEXT;

CREATE INDEX idx_job_runs_queued_target ON job_runs (target_agent_id) WHERE status = 'queued';
CREATE INDEX idx_job_runs_active_trigger ON job_runs (job_id, trigger_id) WHERE status IN ('queued', 'running');
