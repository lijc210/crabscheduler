-- Node identity is now the agent name alone, so the page-set capacity override
-- is keyed by name too. Collapse the legacy (name, hostname) pairs first.
--
-- Only the control-plane database ever writes this table; workspace databases
-- hold an empty copy, so this rebuild is safe for both.
CREATE TABLE agent_capacity_overrides_by_name (
    name     TEXT PRIMARY KEY NOT NULL,
    hostname TEXT NOT NULL,
    capacity INTEGER NOT NULL CHECK (capacity BETWEEN 1 AND 256)
);

INSERT INTO agent_capacity_overrides_by_name (name, hostname, capacity)
SELECT candidate.name, candidate.hostname, candidate.capacity
FROM agent_capacity_overrides AS candidate
WHERE NOT EXISTS (
    SELECT 1 FROM agent_capacity_overrides AS other
    WHERE other.name = candidate.name
      AND (other.capacity > candidate.capacity
           OR (other.capacity = candidate.capacity AND other.hostname < candidate.hostname))
);

DROP TABLE agent_capacity_overrides;

ALTER TABLE agent_capacity_overrides_by_name RENAME TO agent_capacity_overrides;
