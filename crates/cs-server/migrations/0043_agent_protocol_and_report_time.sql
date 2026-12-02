-- When the node last reported its script release state.
--
-- This table exists in both the control-plane database and every workspace
-- database. `agents` does not: workspace databases drop it during the one-time
-- identity migration, so its `protocol_version` column is added by
-- `ensure_agent_columns` instead of from this shared migration set.
ALTER TABLE workspace_agent_releases ADD COLUMN reported_at TEXT;
