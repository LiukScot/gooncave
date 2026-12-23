-- Records changed on this device that the sync folder does not hold yet.
CREATE TABLE sync_unsent (
  kind TEXT NOT NULL,
  record_key TEXT NOT NULL,
  PRIMARY KEY (kind, record_key)
) WITHOUT ROWID;
-- What this device has already taken from its sync folder: the version of the full file, and the
-- names and sizes of the files with later changes. Without a row the folder is read whole.
CREATE TABLE sync_folder_state (
  place TEXT PRIMARY KEY NOT NULL,
  etag TEXT NOT NULL,
  files TEXT NOT NULL
);
