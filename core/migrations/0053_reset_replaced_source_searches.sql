CREATE TRIGGER IF NOT EXISTS reset_replaced_source_searches AFTER UPDATE OF sha256 ON files
WHEN OLD.sha256 <> NEW.sha256
BEGIN
  DELETE FROM source_retries WHERE file_id = NEW.id;
  DELETE FROM provider_runs WHERE file_id = NEW.id AND provider IN ('FLUFFLE', 'SAUCENAO');
END;
