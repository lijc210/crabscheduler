-- Initial schema for crabscheduler.
-- Timestamps are stored as RFC3339 strings in UTC so they compare
-- lexicographically, which keeps lease/heartbeat queries simple.

CREATE TABLE IF NOT EXISTS jobs (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    command         TEXT NOT NULL,
    working_dir     TEXT,
    schedule_kind   TEXT NOT NULL,
    schedule_expr   TEXT NOT NULL DEFAULT '',
    enabled         INTEGER NOT NULL DEFAULT 1,
    max_concurrency INTEGER NOT NULL DEFAULT 1,
    timeout_secs    INTEGER NOT NULL DEFAULT 300,
    labels          TEXT NOT NULL DEFAULT '{}',
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_jobs_enabled ON jobs (enabled);

CREATE TABLE IF NOT EXISTS job_runs (
    id               TEXT PRIMARY KEY NOT NULL,
    job_id           TEXT NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    agent_id         TEXT,
    status           TEXT NOT NULL,
    trigger          TEXT NOT NULL,
    attempt          INTEGER NOT NULL DEFAULT 1,
    exit_code        INTEGER,
    output           TEXT,
    error            TEXT,
    duration_ms      INTEGER,
    queued_at        TEXT NOT NULL,
    started_at       TEXT,
    finished_at      TEXT,
    lease_expires_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_job_runs_job ON job_runs (job_id, queued_at DESC);
CREATE INDEX IF NOT EXISTS idx_job_runs_status ON job_runs (status);
CREATE INDEX IF NOT EXISTS idx_job_runs_queue ON job_runs (status, queued_at);

CREATE TABLE IF NOT EXISTS agents (
    id                TEXT PRIMARY KEY NOT NULL,
    name              TEXT NOT NULL,
    hostname          TEXT NOT NULL,
    os                TEXT NOT NULL,
    arch              TEXT NOT NULL,
    version           TEXT NOT NULL,
    labels            TEXT NOT NULL DEFAULT '{}',
    capacity          INTEGER NOT NULL DEFAULT 1,
    status            TEXT NOT NULL DEFAULT 'online',
    last_heartbeat_at TEXT NOT NULL,
    registered_at     TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_identity ON agents (name, hostname);