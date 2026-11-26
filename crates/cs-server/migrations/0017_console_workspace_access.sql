ALTER TABLE console_users ADD COLUMN can_write INTEGER NOT NULL DEFAULT 0
    CHECK (can_write IN (0, 1));
ALTER TABLE console_users ADD COLUMN workspace_ids TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(workspace_ids) AND json_type(workspace_ids) = 'array');
