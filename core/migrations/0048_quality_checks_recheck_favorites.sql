-- Before the fix of PR #769 a favorite GoonCave saved itself was compared with its own file and
-- recorded as not better, and a favorite with that outcome is never compared again. Each such
-- favorite is compared once more: by its favorites sync on sites that sync daily, by the worker
-- otherwise.
DELETE FROM quality_checks WHERE outcome = 'not-better' AND EXISTS (
  SELECT 1 FROM favorite_items fi
  WHERE fi.provider = quality_checks.provider AND fi.remote_id = quality_checks.remote_id
);
