-- Why a node could not install a published script version. The id list lives in
-- failed_releases; this holds a JSON object keyed by commit so the console can
-- show the reason instead of only "failed, will retry".
ALTER TABLE workspace_agent_releases ADD COLUMN release_errors TEXT;
