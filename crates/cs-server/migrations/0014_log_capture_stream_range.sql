-- SQLite cannot change an existing column's CHECK or DEFAULT in place.
CREATE TABLE runtime_settings_new (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    poll_interval_secs INTEGER NOT NULL CHECK (poll_interval_secs BETWEEN 1 AND 2147483647),
    check_interval_secs INTEGER NOT NULL CHECK (check_interval_secs BETWEEN 1 AND 2147483647),
    offline_after_secs INTEGER NOT NULL CHECK (offline_after_secs BETWEEN 1 AND 2147483647),
    updated_at TEXT,
    log_head_lines INTEGER NOT NULL DEFAULT 100 CHECK (log_head_lines BETWEEN 0 AND 10000),
    log_tail_lines INTEGER NOT NULL DEFAULT 1000 CHECK (log_tail_lines BETWEEN 0 AND 10000),
    log_max_stream_kib INTEGER NOT NULL DEFAULT 256 CHECK (log_max_stream_kib BETWEEN 1 AND 10240),
    CHECK (offline_after_secs > poll_interval_secs AND offline_after_secs >= check_interval_secs)
);

-- 1024 was the old default and was not distinguishable from an explicit 1024.
INSERT INTO runtime_settings_new (
    id, poll_interval_secs, check_interval_secs, offline_after_secs, updated_at,
    log_head_lines, log_tail_lines, log_max_stream_kib
)
SELECT id, poll_interval_secs, check_interval_secs, offline_after_secs, updated_at,
       log_head_lines, log_tail_lines,
       CASE log_max_stream_kib WHEN 1024 THEN 256 ELSE log_max_stream_kib END
FROM runtime_settings;

DROP TABLE runtime_settings;
ALTER TABLE runtime_settings_new RENAME TO runtime_settings;
