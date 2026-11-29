ALTER TABLE jobs ADD COLUMN workflow_owned INTEGER NOT NULL DEFAULT 0;

CREATE TABLE workflow_steps_independent (
    id          TEXT PRIMARY KEY NOT NULL,
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    definition  TEXT NOT NULL,
    UNIQUE (workflow_id, position)
);

INSERT INTO workflow_steps_independent (id, workflow_id, position, definition)
SELECT ws.id, ws.workflow_id, ws.position,
       json_object(
           'id', ws.id,
           'name', j.name,
           'description', j.description,
           'command', j.command,
           'scriptPath', j.script_path,
           'workingDir', j.working_dir,
           'agentIds', json(j.agent_ids),
           'executionMode', j.execution_mode,
           'maxConcurrency', j.max_concurrency,
           'timeoutSecs', j.timeout_secs,
           'labels', json(j.labels),
           'execution', json(j.execution),
           'notification', json(j.notification)
       )
FROM workflow_steps ws JOIN jobs j ON j.id = ws.job_id;

-- Active legacy runs also need immutable execution snapshots. Rehome their
-- unfinished steps and job runs to hidden execution jobs before the original
-- task records become independent again.
CREATE TABLE _workflow_step_migration (
    step_id            TEXT PRIMARY KEY NOT NULL,
    original_job_id    TEXT NOT NULL,
    execution_job_id   TEXT NOT NULL UNIQUE
);

INSERT INTO _workflow_step_migration (step_id, original_job_id, execution_job_id)
SELECT step.id, step.job_id,
       lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
       substr(lower(hex(randomblob(2))), 2) || '-a' ||
       substr(lower(hex(randomblob(2))), 2) || '-' || lower(hex(randomblob(6)))
FROM workflow_run_steps step
JOIN workflow_runs run ON run.id = step.workflow_run_id
JOIN jobs job ON job.id = step.job_id
WHERE run.status IN ('queued', 'running') AND step.status IN ('waiting', 'queued', 'running');

INSERT INTO jobs (
    id, name, description, command, working_dir, agent_ids, schedule_kind, schedule_expr,
    enabled, max_concurrency, timeout_secs, labels, created_at, updated_at, script_path,
    execution_mode, execution, notification, resident, resident_stopped, workflow_owned
)
SELECT mapping.execution_job_id, job.name, job.description, job.command, job.working_dir,
       job.agent_ids, 'manual', '', 1, job.max_concurrency, job.timeout_secs, job.labels,
       job.created_at, job.updated_at, job.script_path, job.execution_mode, job.execution,
       job.notification, 0, 0, 1
FROM _workflow_step_migration mapping
JOIN jobs job ON job.id = mapping.original_job_id;

UPDATE workflow_run_steps
SET job_id = (SELECT execution_job_id FROM _workflow_step_migration WHERE step_id = workflow_run_steps.id)
WHERE id IN (SELECT step_id FROM _workflow_step_migration);

UPDATE job_runs
SET job_id = (
    SELECT mapping.execution_job_id
    FROM _workflow_step_migration mapping
    WHERE mapping.step_id = job_runs.workflow_step_run_id
)
WHERE workflow_step_run_id IN (SELECT step_id FROM _workflow_step_migration);

DROP TABLE _workflow_step_migration;

DROP TABLE workflow_steps;
ALTER TABLE workflow_steps_independent RENAME TO workflow_steps;

CREATE INDEX idx_workflow_steps_order ON workflow_steps (workflow_id, position);
CREATE INDEX idx_jobs_workflow_owned ON jobs (workflow_owned);
