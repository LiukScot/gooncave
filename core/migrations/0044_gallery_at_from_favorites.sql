-- A favorite downloaded long after it was made took the download time as its Library date and
-- showed on top of the Library. Its copies take the date of their earliest favorite instead,
-- as `library::date_from_favorites` does from now on; sync carries the date to other devices.
-- Content added again on purpose (`raised_at`) keeps that date. Only a date in the Library's
-- own form counts: another one would sort wrongly and fail to sync.
UPDATE files SET gallery_at = (
  SELECT MIN(fav.created_at) FROM favorite_items fav
  JOIN files f ON f.path = fav.file_path
  WHERE f.sha256 = files.sha256 AND fav.created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9].[0-9][0-9][0-9]Z'
)
WHERE gallery_at > (
    SELECT MIN(fav.created_at) FROM favorite_items fav
    JOIN files f ON f.path = fav.file_path
  WHERE f.sha256 = files.sha256 AND fav.created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9].[0-9][0-9][0-9]Z'
  )
  AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = files.sha256 AND r.raised_at IS NOT NULL);
