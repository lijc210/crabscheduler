-- 修复单库改造后回调通知无法投递的问题。
--
-- 0053 给 webhook_outbox 加了 `workspace_id INTEGER NOT NULL DEFAULT 0`，但
-- 两个入队触发器（0025 / 0030）仍按旧列清单插入，新行永远是 0。投递 worker
-- 只查当前空间（`workspace_id = <id>`），于是这些通知既发不出去，也永远不会
-- 被清理，回调记录自然一直是空的。
--
-- 这里重建触发器，把触发它的那一行所属空间写进队列；再把已经卡住的 0 值行
-- 归到默认空间（它们都是单库改造之后入队的，当时只有默认空间在跑）。
DROP TRIGGER IF EXISTS queue_run_webhook;
CREATE TRIGGER queue_run_webhook AFTER UPDATE OF status ON job_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed', 'timeout')
BEGIN
    INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at)
    SELECT NEW.workspace_id, notification ->> '$.webhookId', json_object(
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

DROP TRIGGER IF EXISTS queue_workflow_webhook;
CREATE TRIGGER queue_workflow_webhook AFTER UPDATE OF status ON workflow_runs
WHEN OLD.status <> NEW.status AND NEW.status IN ('running', 'succeeded', 'failed')
BEGIN
    INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at)
    SELECT NEW.workspace_id, NEW.notification ->> '$.webhookId', json_object(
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

-- 回填卡住的行。没有默认空间时保持原样（空安装本来也不该有队列项）。
UPDATE webhook_outbox
SET workspace_id = (SELECT id FROM workspaces WHERE is_default = 1)
WHERE workspace_id = 0
  AND EXISTS (SELECT 1 FROM workspaces WHERE is_default = 1);
