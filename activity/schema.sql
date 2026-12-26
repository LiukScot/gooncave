CREATE TABLE IF NOT EXISTS reports (
  day TEXT NOT NULL,
  installation TEXT NOT NULL,
  participant TEXT,
  PRIMARY KEY (day, installation)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS totals (
  day TEXT PRIMARY KEY,
  estimated_users INTEGER NOT NULL,
  installations INTEGER NOT NULL,
  multiple_installations INTEGER NOT NULL,
  unlinked INTEGER NOT NULL
);

CREATE VIEW IF NOT EXISTS daily AS
SELECT day, count(*) AS estimated_users, sum(n) AS installations,
       sum(n > 1) AS multiple_installations, sum(unlinked) AS unlinked
FROM (
  SELECT day, participant IS NULL AS unlinked, count(*) AS n
  FROM reports GROUP BY day, participant, coalesce(participant, installation)
) GROUP BY day
UNION ALL SELECT * FROM totals;
