ALTER TABLE agents
ADD COLUMN online_since TEXT NOT NULL DEFAULT '1970-01-01T00:00:00.000Z';

-- Existing agents have no historical online-session timestamp. Use their most
-- recent heartbeat as a conservative start time until their next registration.
UPDATE agents SET online_since = last_heartbeat_at;
