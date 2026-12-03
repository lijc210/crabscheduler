-- Whether the node reported script release state on its latest contact.
-- `ready_releases` alone cannot answer this: legacy contacts deliberately keep
-- the previous value, so an agent with release sync disabled would otherwise
-- keep showing a stale "not ready" status forever.
ALTER TABLE workspace_agent_releases ADD COLUMN reports_releases INTEGER NOT NULL DEFAULT 1;
UPDATE workspace_agent_releases SET reports_releases = 0 WHERE ready_releases IS NULL;
