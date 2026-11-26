ALTER TABLE job_runs ADD COLUMN last_reported_at TEXT;

CREATE INDEX idx_job_runs_running_agent ON job_runs (agent_id) WHERE status = 'running';

-- Keep the existing policy on deployments with registered nodes or saved settings.
UPDATE runtime_settings
SET poll_interval_secs = 5, offline_after_secs = 15
WHERE updated_at IS NULL AND NOT EXISTS (SELECT 1 FROM agents);
