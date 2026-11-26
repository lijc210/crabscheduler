CREATE TABLE runtime_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    poll_interval_secs INTEGER NOT NULL CHECK (poll_interval_secs BETWEEN 1 AND 2147483647),
    check_interval_secs INTEGER NOT NULL CHECK (check_interval_secs BETWEEN 1 AND 2147483647),
    offline_after_secs INTEGER NOT NULL CHECK (offline_after_secs BETWEEN 1 AND 2147483647),
    updated_at TEXT,
    CHECK (offline_after_secs > poll_interval_secs AND offline_after_secs >= check_interval_secs)
);

INSERT INTO runtime_settings (id, poll_interval_secs, check_interval_secs, offline_after_secs)
VALUES (1, 30, 1, 90);
