CREATE TABLE workspace_bindings (
    id TEXT PRIMARY KEY NOT NULL,
    script_root TEXT NOT NULL UNIQUE,
    is_default INTEGER NOT NULL CHECK (is_default IN (0, 1))
);

CREATE UNIQUE INDEX workspace_default ON workspace_bindings(is_default) WHERE is_default = 1;
