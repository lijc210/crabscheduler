-- Drop the seeded `java` runtime: a released Java program is a jar, and an
-- entry can only concatenate its static arguments, the script path and the task
-- arguments — in that order. The launcher needs `-jar` in front of the path,
-- so the seed (`java` with no arguments) runs `java ./app.jar` and fails with
-- "Could not find or load main class ./app.jar" for the most common layout.
-- `python3` and `node` take the path directly, which is why they stay.
--
-- Java tasks run from a script (`java -jar ./app.jar`, which also allows
-- `JAVA_OPTS` and classpaths), or from an entry added on purpose with `-jar`
-- (or `-cp` and a main class) and usually an absolute JDK path so the version
-- is pinned.
--
-- Only the untouched seed is removed: an entry edited from 「参数配置 → 任务运行时」
-- (renamed, pointed at another program, given arguments or environment) is the
-- administrator's own configuration and stays. Running this twice is a no-op.
UPDATE runtime_settings
SET execution_runtimes = (
  SELECT json_group_array(json(item))
  FROM (
    SELECT value AS item, key AS position
    FROM json_each(runtime_settings.execution_runtimes)
    WHERE NOT (
      json_extract(value, '$.id') = 'java'
      AND json_extract(value, '$.name') = 'java'
      AND json_extract(value, '$.program') = 'java'
      AND json_extract(value, '$.args') = '[]'
      AND json_extract(value, '$.env') = '{}'
    )
    ORDER BY position
  )
)
WHERE id = 1;
