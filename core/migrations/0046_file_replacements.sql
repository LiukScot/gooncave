-- A file replaced by a better copy of the same picture. Every device moves the tags, stars,
-- read marks and favorites that still reach the old file to the new one, also those that
-- arrive from a device that had not heard of the replacement yet.
CREATE TABLE file_replacements (
  old_sha256 TEXT PRIMARY KEY NOT NULL,
  new_sha256 TEXT NOT NULL,
  replaced_at TEXT NOT NULL
);
-- The posts already compared with a file, so each download happens once.
CREATE TABLE quality_checks (
  sha256 TEXT NOT NULL,
  provider TEXT NOT NULL,
  remote_id TEXT NOT NULL,
  checked_at TEXT NOT NULL,
  outcome TEXT NOT NULL,
  PRIMARY KEY (sha256, provider, remote_id)
);
