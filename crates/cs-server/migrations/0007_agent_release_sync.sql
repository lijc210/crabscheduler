ALTER TABLE agents ADD COLUMN local_release TEXT;
ALTER TABLE agents ADD COLUMN failed_releases TEXT;
ALTER TABLE agents ADD COLUMN requested_release TEXT;

UPDATE agents SET local_release = json_extract(ready_releases, '$[0]');
CREATE INDEX script_publications_commit_id ON script_publications(commit_id, id);
