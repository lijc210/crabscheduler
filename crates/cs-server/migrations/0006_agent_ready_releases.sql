-- NULL means this registration has not reported release readiness.
ALTER TABLE agents ADD COLUMN ready_releases TEXT;
