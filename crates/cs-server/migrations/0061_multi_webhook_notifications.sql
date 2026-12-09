-- 回调通知支持多个 Webhook：`notification` 从单渠道 `{webhookId, events}`
-- 扩展为 `{webhooks: [{webhookId, events}, ...]}`，每条通知自带事件列表。
--
-- 1. 把 jobs / workflows / workflow_runs 里已有的单渠道 JSON 归一成列表格式，
--    runtime_settings.webhook_defaults 同理；
-- 2. 重建入队触发器：按 `$.webhooks[*]` 逐条判断各自的事件并分别入队，
--    同一次状态变化可以向多个回调各发一份。
DROP TRIGGER IF EXISTS queue_run_webhook;
DROP TRIGGER IF EXISTS queue_workflow_webhook;

UPDATE jobs
SET notification = json_object(
    'webhooks',
    json_array(json_object(
        'webhookId', notification ->> '$.webhookId',
        'events', json(notification ->> '$.events')
    ))
)
WHERE notification IS NOT NULL
  AND json_type(notification, '$.webhooks') IS NULL
  AND json_type(notification, '$.webhookId') IS NOT NULL;

UPDATE workflows
SET notification = json_object(
    'webhooks',
    json_array(json_object(
        'webhookId', notification ->> '$.webhookId',
        'events', json(notification ->> '$.events')
    ))
)
WHERE notification IS NOT NULL
  AND json_type(notification, '$.webhooks') IS NULL
  AND json_type(notification, '$.webhookId') IS NOT NULL;

UPDATE workflow_runs
SET notification = json_object(
    'webhooks',
    json_array(json_object(
        'webhookId', notification ->> '$.webhookId',
        'events', json(notification ->> '$.events')
    ))
)
WHERE notification IS NOT NULL
  AND json_type(notification, '$.webhooks') IS NULL
  AND json_type(notification, '$.webhookId') IS NOT NULL;

UPDATE runtime_settings
SET webhook_defaults = json_object(
    'webhooks',
    json_array(json_object(
        'webhookId', webhook_defaults ->> '$.webhookId',
        'events', json(webhook_defaults ->> '$.events')
    ))
)
WHERE json_type(webhook_defaults, '$.webhooks') IS NULL
  AND json_type(webhook_defaults, '$.webhookId') IS NOT NULL;

CREATE TRIGGER queue_run_webhook AFTER UPDATE OF status ON job_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed', 'timeout')
BEGIN
    INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at)
    SELECT NEW.workspace_id, json_extract(h.value, '$.webhookId'), json_object(
        'event', CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END,
        'status', NEW.status, 'runId', NEW.id, 'jobId', NEW.job_id, 'jobName', j.name,
        'agentId', NEW.agent_id, 'trigger', NEW.trigger, 'exitCode', NEW.exit_code,
        'startedAt', NEW.started_at, 'finishedAt', NEW.finished_at
    ), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM jobs j, json_each(j.notification, '$.webhooks') h
    WHERE j.id = NEW.job_id AND j.notification IS NOT NULL AND EXISTS (
        SELECT 1 FROM json_each(h.value, '$.events')
        WHERE value = CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END
    );
END;

CREATE TRIGGER queue_workflow_webhook AFTER UPDATE OF status ON workflow_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed')
BEGIN
    INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at)
    SELECT NEW.workspace_id, json_extract(h.value, '$.webhookId'), json_object(
        'event', CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END,
        'status', NEW.status, 'workflowRunId', NEW.id, 'workflowId', NEW.workflow_id,
        'workflowName', NEW.workflow_name, 'trigger', NEW.trigger,
        'startedAt', NEW.started_at, 'finishedAt', NEW.finished_at
    ), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM workflow_runs wr, json_each(wr.notification, '$.webhooks') h
    WHERE wr.id = NEW.id AND wr.notification IS NOT NULL AND EXISTS (
        SELECT 1 FROM json_each(h.value, '$.events')
        WHERE value = CASE NEW.status WHEN 'running' THEN 'started' WHEN 'succeeded' THEN 'succeeded' ELSE 'failed' END
    );
END;
