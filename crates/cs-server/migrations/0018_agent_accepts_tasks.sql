ALTER TABLE agents ADD COLUMN accepts_tasks INTEGER NOT NULL DEFAULT 1
    CHECK (accepts_tasks IN (0, 1));
