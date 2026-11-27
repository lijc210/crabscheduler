ALTER TABLE jobs ADD COLUMN execution TEXT;
ALTER TABLE runtime_settings ADD COLUMN execution_runtimes TEXT NOT NULL DEFAULT '[]';
