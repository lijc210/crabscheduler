-- 任务名称唯一（忽略大小写）。软删除的任务不占用名称；工作流运行产生的
-- 临时执行任务（workflow_owned = 1）也不参与唯一约束，同一步骤可并发多次。
-- 历史重名数据：每组保留最早创建的一条，其余追加 id 片段重命名后再建索引。
UPDATE jobs SET name = name || '（旧-' || substr(id, 1, 8) || '）'
WHERE deleted_at IS NULL
  AND workflow_owned = 0
  AND id NOT IN (
    SELECT MIN(id) FROM jobs
    WHERE deleted_at IS NULL AND workflow_owned = 0
    GROUP BY name COLLATE NOCASE
  );

CREATE UNIQUE INDEX IF NOT EXISTS idx_jobs_name_unique
    ON jobs (name COLLATE NOCASE)
    WHERE deleted_at IS NULL AND workflow_owned = 0;
