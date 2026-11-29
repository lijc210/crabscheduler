-- Seed the standard execution runtimes (python/node/java) for every install.
--
-- This only appends runtimes whose `id` is still missing: existing entries keep
-- their id, name, program, args and env, and are never reordered. The merge is
-- idempotent, so re-running it cannot create duplicates.
--
-- `python` maps to the `python3` executable because that is the name shipped by
-- current macOS/Linux distributions; older systems without `python3` can edit
-- the entry from 「参数配置 > 运行时」.
--
-- Runtime configuration only describes how to launch a script. The agent never
-- installs or probes these programs, so they must already exist on the host.
UPDATE runtime_settings
SET execution_runtimes = (
  SELECT json_group_array(json(item))
  FROM (
    SELECT value AS item FROM json_each(runtime_settings.execution_runtimes)
    UNION ALL
    SELECT value
    FROM json_each('[{"id":"python","name":"python","program":"python3","args":[],"env":{}},{"id":"node","name":"node","program":"node","args":[],"env":{}},{"id":"java","name":"java","program":"java","args":[],"env":{}}]') AS defaults
    WHERE defaults.value->>'id' NOT IN (
      SELECT existing.value->>'id' FROM json_each(runtime_settings.execution_runtimes) AS existing
    )
  )
)
WHERE id = 1;
