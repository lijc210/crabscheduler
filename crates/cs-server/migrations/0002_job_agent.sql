-- Pin a job to one executor node. NULL keeps the previous behaviour where any
-- online agent whose labels satisfy the job may claim it.
ALTER TABLE jobs ADD COLUMN agent_id TEXT;

CREATE INDEX IF NOT EXISTS idx_jobs_agent ON jobs (agent_id);
