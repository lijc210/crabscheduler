-- Drop the seeded `docker` runtime: containerised tasks belong in the script.
--
-- `docker` was seeded as `docker` + `run --rm`, but a runtime entry only
-- concatenates its static arguments, the script path and the task arguments —
-- it can neither expand `$PWD` nor mount the release directory, so the container
-- never saw the script it was asked to run. A script executed by `shell`
-- (`docker run ... -v "$PWD:$PWD" -w "$PWD" ...`) expresses all of it, keeps the
-- arguments versioned with the code and survives changes to the other runtimes.
--
-- Only the untouched seed is removed: an entry edited from 「参数配置 → 任务运行时」
-- (renamed, pointed at another program, given other arguments or environment) is
-- the administrator's own configuration and stays. Running this twice is a no-op.
UPDATE runtime_settings
SET execution_runtimes = (
  SELECT json_group_array(json(item))
  FROM (
    SELECT value AS item, key AS position
    FROM json_each(runtime_settings.execution_runtimes)
    WHERE NOT (
      json_extract(value, '$.id') = 'docker'
      AND json_extract(value, '$.name') = 'docker'
      AND json_extract(value, '$.program') = 'docker'
      AND json_extract(value, '$.args') = '["run","--rm"]'
      AND json_extract(value, '$.env') = '{}'
    )
    ORDER BY position
  )
)
WHERE id = 1;
