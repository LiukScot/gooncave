-- The person's last choice about a post's favorite, shared between devices:
--   removed      unfavorited in GoonCave; nothing favorites it again on its own
--   refavorited  removed, then favorited again on the site; only the duplicate policy may keep it
--   favorite     favorited in GoonCave, kept so that it wins over an older removal elsewhere
-- It replaces declined_favorites, whose WITHOUT ROWID rows never reach SQLite's update hook,
-- which tells the sync what changed. The old table stays, unused, until a later release: the
-- previous version still reads it.
CREATE TABLE favorite_choices (
  user_id TEXT NOT NULL,
  site_id TEXT NOT NULL,
  remote_id TEXT NOT NULL,
  choice TEXT NOT NULL CHECK (choice IN ('removed', 'refavorited', 'favorite')),
  changed_at TEXT NOT NULL,
  PRIMARY KEY (user_id, site_id, remote_id)
);
-- A favorite saved after its removal came back from the site. An older one is a link whose file
-- could not be deleted.
INSERT INTO favorite_choices (user_id, site_id, remote_id, choice, changed_at)
SELECT d.user_id, d.site_id, d.remote_id,
  CASE WHEN EXISTS (
    SELECT 1 FROM favorite_items fav
    JOIN user_booru_sites s ON s.user_id = fav.user_id AND fav.provider = COALESCE(s.preset_key, s.id)
    WHERE s.id = d.site_id AND fav.user_id = d.user_id AND fav.remote_id = d.remote_id
      AND fav.created_at > d.declined_at
  ) THEN 'refavorited' ELSE 'removed' END,
  d.declined_at
FROM declined_favorites d;
