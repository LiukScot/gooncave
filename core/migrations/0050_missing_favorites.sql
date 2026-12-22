-- The saved favorites that their site did not offer in the last full favorites sync, mostly
-- posts the site deleted. A device that does not keep every file must not free them: the site
-- cannot give them back. Both tables belong to this device, which reads the sites itself.
CREATE TABLE missing_favorites (
  provider TEXT NOT NULL,
  remote_id TEXT NOT NULL,
  noticed_at TEXT NOT NULL,
  PRIMARY KEY (provider, remote_id)
);
-- When this device last read the whole favorites list of a site.
CREATE TABLE favorite_listings (
  provider TEXT PRIMARY KEY NOT NULL,
  completed_at TEXT NOT NULL
);
