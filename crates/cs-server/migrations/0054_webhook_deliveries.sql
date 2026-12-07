-- 回调投递历史。
--
-- webhook_outbox 只保存「还没投出去」的项：一旦投递成功，或重试次数用尽
-- 被放弃，那一行就删掉了，控制台因此看不到「发过什么、对方回了什么」。
-- 这张表保存每次实际尝试的请求参数与结果，供「执行记录 → 回调记录」排查。
--
-- 记录的是渲染后的请求（占位符已替换），所以历史能还原当时的真实内容；
-- 回调改名或删除也不影响已记录的行，名称和地址按发送时的快照保存。
CREATE TABLE webhook_deliveries (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id  INTEGER NOT NULL DEFAULT 0,
    webhook_id    TEXT NOT NULL,
    webhook_name  TEXT NOT NULL,
    url           TEXT NOT NULL,
    event         TEXT NOT NULL,
    run_id        TEXT,
    -- succeeded（成功）| failed（失败，仍会重试）| exhausted（重试用尽）
    -- | skipped（回调已删除，未发送）
    outcome       TEXT NOT NULL,
    status_code   INTEGER,
    error         TEXT,
    -- 接收端响应体摘要，写入前截断到 1 KiB。
    response      TEXT,
    attempts      INTEGER NOT NULL,
    duration_ms   INTEGER NOT NULL,
    content_type  TEXT NOT NULL,
    headers       TEXT NOT NULL,
    body          TEXT NOT NULL,
    payload       TEXT NOT NULL,
    created_at    TEXT NOT NULL
);
CREATE INDEX idx_webhook_deliveries_workspace
    ON webhook_deliveries (workspace_id, id DESC);
