-- Offline detection should surface a stopped node within about a minute, and a
-- one-second sweep is busier than the console can ever show. Move installations
-- that never saved a policy to 30 s heartbeat / 5 s sweep / 60 s timeout.
--
-- Rows with `updated_at` set were saved by an administrator, so their numbers
-- stay untouched even when they happen to equal the old defaults.
UPDATE runtime_settings
SET poll_interval_secs = 30, check_interval_secs = 5, offline_after_secs = 60
WHERE id = 1
  AND updated_at IS NULL
  AND poll_interval_secs = 30
  AND check_interval_secs = 1
  AND offline_after_secs = 90;
