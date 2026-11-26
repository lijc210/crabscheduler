ALTER TABLE runtime_settings ADD COLUMN log_max_stream_kib INTEGER NOT NULL DEFAULT 1024
    CHECK (log_max_stream_kib BETWEEN 1 AND 3072);
