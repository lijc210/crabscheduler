-- Seed the standard execution runtimes (shell/python/node/java/docker) in the
-- order the console lists them.
--
-- The list is rebuilt by id: an entry that already exists is reused verbatim, so
-- an administrator that changed the program, the arguments or the environment of
-- `python` keeps those settings, and missing ids are filled with the defaults
-- below. Runtimes added by hand are appended after the standard set instead of
-- being dropped, and no id is ever duplicated. There is no way to reorder
-- runtimes in the console, so rewriting the array cannot undo a manual choice.
--
-- `python` maps to `python3` because that is the name shipped by current
-- macOS/Linux distributions, `shell` maps to `sh` (the same interpreter used
-- when a task selects no runtime at all) and `docker` starts from `docker run
-- --rm`: the image and the mounts belong to the job, so edit the entry or pass
-- the full `docker run` arguments as task arguments.
--
-- Runtime configuration only describes how to launch a script. The agent never
-- installs or probes these programs, so they must already exist on the host.
WITH standard(id, position, definition) AS (
  VALUES
    ('shell',  0, '{"id":"shell","name":"shell","program":"sh","args":[],"env":{}}'),
    ('python', 1, '{"id":"python","name":"python","program":"python3","args":[],"env":{}}'),
    ('node',   2, '{"id":"node","name":"node","program":"node","args":[],"env":{}}'),
    ('java',   3, '{"id":"java","name":"java","program":"java","args":[],"env":{}}'),
    ('docker', 4, '{"id":"docker","name":"docker","program":"docker","args":["run","--rm"],"env":{}}')
)
UPDATE runtime_settings
SET execution_runtimes = (
  SELECT json_group_array(json(definition))
  FROM (
    -- The standard runtimes first, in the order above, using the stored entry
    -- when the id is already configured.
    SELECT COALESCE(
             (
               SELECT existing.value
               FROM json_each(runtime_settings.execution_runtimes) AS existing
               WHERE json_extract(existing.value, '$.id') = standard.id
             ),
             standard.definition
           ) AS definition,
           standard.position AS position
    FROM standard
    UNION ALL
    -- Everything the administrator added stays, in its original order, after
    -- the standard set.
    SELECT existing.value,
           100 + CAST(existing.key AS INTEGER) AS position
    FROM json_each(runtime_settings.execution_runtimes) AS existing
    WHERE json_extract(existing.value, '$.id') NOT IN (SELECT id FROM standard)
    ORDER BY position
  )
)
WHERE id = 1;
