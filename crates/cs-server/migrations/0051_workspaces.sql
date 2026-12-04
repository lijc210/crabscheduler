CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    script_root TEXT NOT NULL UNIQUE,
    is_default INTEGER NOT NULL CHECK (is_default IN (0, 1)),
    created_at TEXT NOT NULL
);

INSERT INTO workspaces (id, name, script_root, is_default, created_at)
SELECT id, id, script_root, is_default, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM workspace_bindings;

UPDATE workspaces
SET is_default = 1
WHERE id = 'default'
  AND NOT EXISTS (SELECT 1 FROM workspaces WHERE is_default = 1);

CREATE UNIQUE INDEX idx_workspaces_default ON workspaces(is_default) WHERE is_default = 1;

DROP TABLE workspace_bindings;
