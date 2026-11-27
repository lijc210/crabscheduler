ALTER TABLE jobs ADD COLUMN notification TEXT;
ALTER TABLE runtime_settings ADD COLUMN webhooks TEXT NOT NULL DEFAULT '[]';

CREATE TABLE webhook_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    webhook_id TEXT NOT NULL,
    payload TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    available_at TEXT NOT NULL
);
CREATE INDEX webhook_outbox_available ON webhook_outbox (available_at, id);

-- Queue notifications in the same transaction as the run transition, regardless
-- of whether it came from an Agent report or the server's expiry checks.
CREATE TRIGGER queue_run_webhook AFTER UPDATE OF status ON job_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed', 'timeout')
BEGIN
    INSERT INTO webhook_outbox (webhook_id, payload, available_at)
    SELECT notification ->> '$.webhookId', json_object(
        'event', CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END,
        'status', NEW.status, 'runId', NEW.id, 'jobId', NEW.job_id, 'jobName', j.name,
        'agentId', NEW.agent_id, 'trigger', NEW.trigger, 'exitCode', NEW.exit_code,
        'startedAt', NEW.started_at, 'finishedAt', NEW.finished_at
    ), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM jobs j
    WHERE j.id = NEW.job_id AND j.notification IS NOT NULL AND EXISTS (
        SELECT 1 FROM json_each(j.notification, '$.events')
        WHERE value = CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END
    );
END;
