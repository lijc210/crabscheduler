ALTER TABLE jobs ADD COLUMN agent_ids TEXT NOT NULL DEFAULT '[]';

UPDATE jobs SET agent_ids = json_array(agent_id) WHERE agent_id IS NOT NULL;

DROP INDEX idx_jobs_agent;
ALTER TABLE jobs DROP COLUMN agent_id;
