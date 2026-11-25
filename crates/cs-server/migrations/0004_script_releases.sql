CREATE TABLE script_releases (
    commit_id TEXT PRIMARY KEY,
    manifest TEXT NOT NULL
);

CREATE TABLE script_publications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    commit_id TEXT NOT NULL REFERENCES script_releases(commit_id),
    published_at TEXT NOT NULL
);

ALTER TABLE jobs ADD COLUMN script_path TEXT;
ALTER TABLE job_runs ADD COLUMN script_path TEXT;
ALTER TABLE job_runs ADD COLUMN script_commit TEXT REFERENCES script_releases(commit_id);
