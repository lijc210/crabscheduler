CREATE TABLE agent_capacity_overrides (
    name TEXT NOT NULL,
    hostname TEXT NOT NULL,
    capacity INTEGER NOT NULL CHECK (capacity BETWEEN 1 AND 256),
    PRIMARY KEY (name, hostname)
);
