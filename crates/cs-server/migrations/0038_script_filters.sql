ALTER TABLE runtime_settings ADD COLUMN script_hidden_patterns TEXT NOT NULL DEFAULT '[]';
ALTER TABLE runtime_settings ADD COLUMN script_filters_updated_at TEXT;
