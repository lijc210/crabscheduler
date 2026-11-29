-- Restore the standard heartbeat defaults for installations that still use the
-- untouched policy introduced by the previous heartbeat migration.
UPDATE runtime_settings
SET poll_interval_secs = 30, offline_after_secs = 90
WHERE id = 1
  AND updated_at IS NULL
  AND poll_interval_secs = 5
  AND check_interval_secs = 1
  AND offline_after_secs = 15;
