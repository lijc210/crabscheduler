ALTER TABLE runtime_settings ADD COLUMN log_head_lines INTEGER NOT NULL DEFAULT 100
    CHECK (log_head_lines BETWEEN 0 AND 10000);
ALTER TABLE runtime_settings ADD COLUMN log_tail_lines INTEGER NOT NULL DEFAULT 1000
    CHECK (log_tail_lines BETWEEN 0 AND 10000);
