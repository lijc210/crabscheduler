-- Apply the standard retention defaults to untouched legacy installations
-- where retention was disabled by the old zero-valued migration defaults.
UPDATE runtime_settings
SET run_retention_days = 30,
    script_release_retention_count = 10,
    agent_release_retention_count = 5
WHERE id = 1
  AND updated_at IS NULL
  AND run_retention_days = 0
  AND script_release_retention_count = 0
  AND agent_release_retention_count = 0;
