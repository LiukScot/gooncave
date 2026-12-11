-- What the post said about its file when it was last looked at, so a post whose file the site
-- replaced with a better one is compared again.
ALTER TABLE quality_checks ADD COLUMN announced TEXT;
