ALTER TABLE runtime_settings ADD COLUMN run_retention_days INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runtime_settings ADD COLUMN script_release_retention_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runtime_settings ADD COLUMN agent_release_retention_count INTEGER NOT NULL DEFAULT 0;
