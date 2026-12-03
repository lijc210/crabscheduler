-- Workflow steps become a DAG: every step lists the steps that must succeed
-- before it may be queued. `position` stays as the definition order used for
-- display and as a stable tie-breaker for the scheduler.
ALTER TABLE workflow_run_steps ADD COLUMN depends_on TEXT NOT NULL DEFAULT '[]';

-- Existing definitions only ever ran as a chain, so point each step at its
-- predecessor to keep those workflows behaving exactly as before.
UPDATE workflow_steps
SET definition = json_set(definition, '$.dependsOn', json(COALESCE((
    SELECT json_group_array(p.id)
    FROM workflow_steps p
    WHERE p.workflow_id = workflow_steps.workflow_id
      AND p.position = (
          SELECT MAX(q.position) FROM workflow_steps q
          WHERE q.workflow_id = workflow_steps.workflow_id
            AND q.position < workflow_steps.position
      )
), '[]')));

-- Mirror the same chain on run snapshots. `depends_on` stores run-step ids, not
-- definition step ids, because a run is self-contained once queued.
UPDATE workflow_run_steps
SET depends_on = COALESCE((
    SELECT json_group_array(p.id)
    FROM workflow_run_steps p
    WHERE p.workflow_run_id = workflow_run_steps.workflow_run_id
      AND p.position = (
          SELECT MAX(q.position) FROM workflow_run_steps q
          WHERE q.workflow_run_id = workflow_run_steps.workflow_run_id
            AND q.position < workflow_run_steps.position
      )
), '[]')
WHERE position > 0;

CREATE INDEX idx_workflow_run_steps_run ON workflow_run_steps (workflow_run_id, position);
