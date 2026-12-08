-- Indexes for the list pages whose tables grow without bound.
--
-- 运行记录 lists one workspace's runs newest first and skips workflow-step runs.
-- `job_runs` already indexes (workspace_id, job_id, queued_at) and
-- (workspace_id, status, queued_at), but neither can produce that order, so
-- SQLite materialised every run of the workspace and sorted it on each page
-- load. The partial index matches the filter exactly, so both the page and its
-- COUNT(*) walk straight down the index and stop after LIMIT + OFFSET rows.
CREATE INDEX idx_job_runs_workspace_queued
    ON job_runs (workspace_id, queued_at DESC)
    WHERE workflow_step_run_id IS NULL;

-- Filtering the same page by node (`agent_id = ? OR (status = 'queued' AND
-- target_agent_id = ?)`) used to sort the whole workspace as well. With this
-- index the planner resolves the first branch through an index scan and only
-- sorts the runs of that one node.
CREATE INDEX idx_job_runs_workspace_agent
    ON job_runs (workspace_id, agent_id, queued_at DESC);

-- 工作流记录 orders by queued_at but only had (workspace_id, started_at DESC),
-- so the list scanned the table and sorted it; the count was an index scan of
-- the primary key. One index serves both.
CREATE INDEX idx_workflow_runs_workspace_queued
    ON workflow_runs (workspace_id, queued_at DESC);
