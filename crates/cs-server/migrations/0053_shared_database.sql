-- 工作空间从「一空间一库」改为共享主库，空间数据按 workspace_id 区分。
--
-- 背景：旧架构里默认空间的业务数据在主库，其他空间各占一个
-- `<主库>.workspaces/<id>.sqlite`。这让「切换默认空间」「改名」「备份」
-- 都变成了跨库操作。改成单库后，这些都退化为普通 SQL。
--
-- 旧空间库的数据由启动时的 `adopt_legacy_databases` 合并进来：它按
-- `INSERT INTO main.<table> SELECT * FROM old.<table>` 搬运（两个库跑的是
-- 同一套迁移，列顺序一致），随后把新行的 workspace_id 从 0 改成该空间的 id。
--
-- 归属划分：
--   * 空间表（本迁移加 workspace_id）：jobs、job_runs、job_groups、workflows、
--     workflow_steps、workflow_runs、workflow_run_steps、webhook_outbox、
--     workspace_agent_releases。
--   * 全局表（不加）：workspaces、agents、agent_capacity_overrides、
--     runtime_settings、console_users、backup_settings、expired_run_logs。
--   * 脚本表（不加）：script_releases 按 commit_id 内容寻址、全局共享；
--     script_snapshots 与 script_publications 已有 scope 列区分空间，只需
--     把快照的唯一性从「全局 version_id」放宽到「scope + version_id」。

-- 1. 空间表加列。默认 0 表示「尚未归属」，回填后即被覆盖；新插入的行必须
--    显式带上 workspace_id，因此 0 永远不会留在正式数据里。
ALTER TABLE jobs ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE job_runs ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE job_groups ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflows ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_steps ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_runs ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_run_steps ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE webhook_outbox ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT 0;

-- workspace_agent_releases 的主键是 agent_id，同一个节点在多个空间各有一行，
-- 单库后会主键冲突，必须改成复合主键。
CREATE TABLE workspace_agent_releases_shared (
    workspace_id     INTEGER NOT NULL DEFAULT 0,
    agent_id         TEXT NOT NULL,
    ready_releases   TEXT,
    failed_releases  TEXT,
    local_release    TEXT,
    reported_at      TEXT,
    reports_releases INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (workspace_id, agent_id)
);
INSERT INTO workspace_agent_releases_shared
    (workspace_id, agent_id, ready_releases, failed_releases, local_release,
     reported_at, reports_releases)
SELECT COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0), agent_id, ready_releases,
       failed_releases, local_release, reported_at, reports_releases
FROM workspace_agent_releases;
DROP TABLE workspace_agent_releases;
ALTER TABLE workspace_agent_releases_shared RENAME TO workspace_agent_releases;

-- 2. 把主库现有数据（也就是默认空间的数据）归到默认空间名下。
--    空安装时 workspaces 为空，子查询返回 NULL，但表里也没有行，不会触发约束。
UPDATE jobs SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE job_runs SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE job_groups SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE workflows SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE workflow_steps SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE workflow_runs SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE workflow_run_steps SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;
UPDATE webhook_outbox SET workspace_id = COALESCE((SELECT id FROM workspaces WHERE is_default = 1), 0) WHERE workspace_id = 0;

-- 3. 唯一约束必须带上 workspace_id，否则不同空间不能有同名任务/分组。
DROP INDEX IF EXISTS idx_jobs_name_unique;
CREATE UNIQUE INDEX idx_jobs_name_unique
    ON jobs (workspace_id, name COLLATE NOCASE)
    WHERE deleted_at IS NULL AND workflow_owned = 0;

DROP INDEX IF EXISTS idx_job_groups_name;
CREATE UNIQUE INDEX idx_job_groups_name
    ON job_groups (workspace_id, name COLLATE NOCASE);

-- 快照按内容寻址，但两个空间发布同一份内容会产生相同的 version_id；
-- 唯一性收敛到 scope 内。
CREATE TABLE script_snapshots_scoped (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    scope      TEXT NOT NULL,
    version_id TEXT NOT NULL,
    manifest   TEXT NOT NULL,
    message    TEXT NOT NULL,
    changes    TEXT NOT NULL,
    UNIQUE (scope, version_id)
);
INSERT INTO script_snapshots_scoped (seq, scope, version_id, manifest, message, changes)
SELECT seq, scope, version_id, manifest, message, changes FROM script_snapshots;
DROP TABLE script_snapshots;
ALTER TABLE script_snapshots_scoped RENAME TO script_snapshots;
CREATE INDEX script_snapshots_scope_seq ON script_snapshots (scope, seq DESC);

-- 4. 复合索引：单库后每条查询都带 workspace_id，原来的单列索引会退化成
--    全表扫描。这里只补高频路径，其余按实际慢查询再加。
CREATE INDEX idx_jobs_workspace ON jobs (workspace_id, enabled);
CREATE INDEX idx_jobs_workspace_group ON jobs (workspace_id, group_id);
CREATE INDEX idx_jobs_workspace_deleted ON jobs (workspace_id, deleted_at);

CREATE INDEX idx_job_runs_workspace_queue ON job_runs (workspace_id, status, queued_at);
CREATE INDEX idx_job_runs_workspace_job ON job_runs (workspace_id, job_id, queued_at DESC);
CREATE INDEX idx_job_runs_workspace_finished ON job_runs (workspace_id, finished_at)
    WHERE status IN ('succeeded', 'failed', 'timeout', 'canceled');

CREATE INDEX idx_workflows_workspace ON workflows (workspace_id, enabled);
CREATE INDEX idx_workflow_runs_workspace ON workflow_runs (workspace_id, started_at DESC);
CREATE INDEX idx_webhook_outbox_workspace ON webhook_outbox (workspace_id, available_at, id);
