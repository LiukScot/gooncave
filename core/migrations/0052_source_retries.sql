ALTER TABLE provider_runs ADD COLUMN imported INTEGER NOT NULL DEFAULT 0;

CREATE TABLE source_retries (
  file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  provider TEXT NOT NULL,
  requested_at TEXT NOT NULL,
  PRIMARY KEY (file_id, provider)
);

CREATE TRIGGER reset_replaced_source_searches AFTER UPDATE OF sha256 ON files
WHEN OLD.sha256 <> NEW.sha256
BEGIN
  DELETE FROM source_retries WHERE file_id = NEW.id;
  DELETE FROM provider_runs WHERE file_id = NEW.id AND provider IN ('FLUFFLE', 'SAUCENAO');
END;
