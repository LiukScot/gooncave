ALTER TABLE provider_runs ADD COLUMN imported INTEGER NOT NULL DEFAULT 0;

CREATE TABLE source_retries (
  file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  provider TEXT NOT NULL,
  requested_at TEXT NOT NULL,
  PRIMARY KEY (file_id, provider)
);
