-- workspaces.id 改为自增整数主键；name 是空间的唯一名称，并继续作为对外标识
-- （路由 `/workspaces/{name}`、用户授权、Agent 工作空间列表都使用 name）。
-- 迁移时保留旧的文本 id 作为 name：它同时是授权数据和按空间命名的 SQLite
-- 文件已经在使用的标识；旧的展示名列不迁移（该表结构从未随版本发布）。
CREATE TABLE workspaces_autoinc (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    script_root TEXT NOT NULL UNIQUE,
    is_default INTEGER NOT NULL CHECK (is_default IN (0, 1)),
    created_at TEXT NOT NULL
);

INSERT INTO workspaces_autoinc (name, script_root, is_default, created_at)
SELECT id, script_root, is_default, created_at
FROM workspaces;

DROP TABLE workspaces;
ALTER TABLE workspaces_autoinc RENAME TO workspaces;

CREATE UNIQUE INDEX idx_workspaces_default ON workspaces(is_default) WHERE is_default = 1;
