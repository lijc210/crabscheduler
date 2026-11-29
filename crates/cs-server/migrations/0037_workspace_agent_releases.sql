CREATE TABLE IF NOT EXISTS workspace_agent_releases (
    agent_id        TEXT PRIMARY KEY NOT NULL,
    ready_releases  TEXT,
    failed_releases TEXT,
    local_release   TEXT
);

INSERT OR IGNORE INTO workspace_agent_releases (agent_id, ready_releases, failed_releases, local_release)
SELECT id, ready_releases, failed_releases, local_release FROM agents;
