CREATE TABLE workflows (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    schedule_kind   TEXT NOT NULL,
    schedule_expr   TEXT NOT NULL DEFAULT '',
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE TABLE workflow_steps (
    id          TEXT PRIMARY KEY NOT NULL,
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    job_id      TEXT NOT NULL UNIQUE REFERENCES jobs (id) ON DELETE RESTRICT,
    position    INTEGER NOT NULL,
    UNIQUE (workflow_id, position)
);

CREATE TABLE workflow_runs (
    id            TEXT PRIMARY KEY NOT NULL,
    workflow_id   TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    status        TEXT NOT NULL,
    trigger       TEXT NOT NULL,
    queued_at     TEXT NOT NULL,
    started_at    TEXT,
    finished_at   TEXT
);

CREATE TABLE workflow_run_steps (
    id             TEXT PRIMARY KEY NOT NULL,
    workflow_run_id TEXT NOT NULL REFERENCES workflow_runs (id) ON DELETE CASCADE,
    job_id         TEXT NOT NULL,
    job_name       TEXT NOT NULL,
    position       INTEGER NOT NULL,
    status         TEXT NOT NULL,
    job_run_id     TEXT,
    finished_at    TEXT,
    UNIQUE (workflow_run_id, position)
);

ALTER TABLE job_runs ADD COLUMN workflow_step_run_id TEXT
    REFERENCES workflow_run_steps (id) ON DELETE SET NULL;

CREATE UNIQUE INDEX idx_job_runs_workflow_step
    ON job_runs (workflow_step_run_id) WHERE workflow_step_run_id IS NOT NULL;
CREATE INDEX idx_workflows_enabled ON workflows (enabled, schedule_kind);
CREATE INDEX idx_workflow_runs_history ON workflow_runs (workflow_id, queued_at DESC);
CREATE INDEX idx_workflow_run_steps_status ON workflow_run_steps (status, position);
