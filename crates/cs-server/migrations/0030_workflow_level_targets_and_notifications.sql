ALTER TABLE workflows ADD COLUMN agent_ids TEXT NOT NULL DEFAULT '[]';
ALTER TABLE workflows ADD COLUMN notification TEXT;
ALTER TABLE workflow_runs ADD COLUMN notification TEXT;

-- Preserve the old step-level targeting where it can be represented globally:
-- an unrestricted step keeps the workflow unrestricted, otherwise use the union.
UPDATE workflows
SET agent_ids = COALESCE((
    SELECT CASE
        WHEN EXISTS (
            SELECT 1 FROM workflow_steps ws, json_each(ws.definition, '$.agentIds') a
            WHERE ws.workflow_id = workflows.id
        ) AND NOT EXISTS (
            SELECT 1 FROM workflow_steps ws
            WHERE ws.workflow_id = workflows.id
              AND COALESCE(json_array_length(json_extract(ws.definition, '$.agentIds')), 0) = 0
        ) THEN (
            SELECT json_group_array(agent_id) FROM (
                SELECT DISTINCT a.value AS agent_id
                FROM workflow_steps ws, json_each(ws.definition, '$.agentIds') a
                WHERE ws.workflow_id = workflows.id
            )
        )
        ELSE '[]'
    END
), '[]'),
notification = (
    SELECT json_extract(ws.definition, '$.notification')
    FROM workflow_steps ws
    WHERE ws.workflow_id = workflows.id
      AND json_type(ws.definition, '$.notification') = 'object'
    ORDER BY ws.position LIMIT 1
);

-- Existing active executions have their own job snapshots. New executions no
-- longer expose per-step node/notification settings in the workflow definition.
UPDATE workflow_steps
SET definition = json_remove(definition, '$.agentIds', '$.notification');

UPDATE workflow_runs
SET notification = (SELECT notification FROM workflows WHERE workflows.id = workflow_runs.workflow_id)
WHERE status NOT IN ('queued', 'running');

CREATE TRIGGER queue_workflow_webhook AFTER UPDATE OF status ON workflow_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed')
BEGIN
    INSERT INTO webhook_outbox (webhook_id, payload, available_at)
    SELECT NEW.notification ->> '$.webhookId', json_object(
        'event', CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END,
        'status', NEW.status, 'workflowRunId', NEW.id, 'workflowId', NEW.workflow_id,
        'workflowName', NEW.workflow_name, 'trigger', NEW.trigger,
        'startedAt', NEW.started_at, 'finishedAt', NEW.finished_at
    ), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE NEW.notification IS NOT NULL AND EXISTS (
        SELECT 1 FROM json_each(NEW.notification, '$.events')
        WHERE value = CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END
    );
END;
