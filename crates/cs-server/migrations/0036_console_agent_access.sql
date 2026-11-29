ALTER TABLE console_users ADD COLUMN agent_ids TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(agent_ids) AND json_type(agent_ids) = 'array');
ALTER TABLE console_users ADD COLUMN agent_labels TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(agent_labels) AND json_type(agent_labels) = 'array');
