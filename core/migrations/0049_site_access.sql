-- What each site last answered about reading posts, favorites and the saved sign-in, kept from
-- the requests GoonCave makes anyway, so Accounts shows it without asking the site again. It
-- belongs to this device: another device has its own network and its own sessions.
CREATE TABLE site_access (
  site_id TEXT NOT NULL REFERENCES user_booru_sites(id) ON DELETE CASCADE,
  line TEXT NOT NULL CHECK (line IN ('read', 'favorites', 'login')),
  state TEXT NOT NULL CHECK (state IN ('ok', 'missing', 'refused')),
  message TEXT,
  checked_at INTEGER NOT NULL,
  PRIMARY KEY (site_id, line)
);
