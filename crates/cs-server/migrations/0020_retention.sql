CREATE TABLE expired_run_logs (
    run_id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL,
    log_hash TEXT NOT NULL
);

CREATE INDEX idx_finished_runs ON job_runs (finished_at)
    WHERE status IN ('succeeded', 'failed', 'timeout', 'canceled');

CREATE INDEX idx_job_runs_script_commit ON job_runs (script_commit);
