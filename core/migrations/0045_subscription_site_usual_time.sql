-- How long one search of each site usually takes on this device, so the feed can tell a slow
-- connection or site from a normal one. NULL until the site is first read.
ALTER TABLE subscription_sites ADD COLUMN usual_ms INTEGER;
