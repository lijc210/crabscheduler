-- Consecutive-failure guard for tasks and workflows. It used to be a server
-- configuration file value; it is now a console setting so it can be changed
-- without a restart. 0 keeps the guard off.
ALTER TABLE runtime_settings
    ADD COLUMN auto_disable_after_failures INTEGER NOT NULL DEFAULT 10
    CHECK (auto_disable_after_failures BETWEEN 0 AND 100);
