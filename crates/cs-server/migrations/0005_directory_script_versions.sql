-- Legacy publications had no directory provenance. Keep them for pinned runs,
-- but never treat them as the active publication of a configured directory.
ALTER TABLE script_publications ADD COLUMN scope TEXT;
CREATE INDEX script_publications_scope_id ON script_publications(scope, id DESC);

CREATE TABLE script_snapshots (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL,
    version_id TEXT NOT NULL UNIQUE,
    manifest TEXT NOT NULL,
    message TEXT NOT NULL,
    changes TEXT NOT NULL
);
CREATE INDEX script_snapshots_scope_seq ON script_snapshots(scope, seq DESC);
