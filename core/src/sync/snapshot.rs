//! Reading, staging and writing the snapshot of every record that the sync folder holds.

use super::*;

pub(super) struct Remote {
    pub(super) kind: String,
    pub(super) key: String,
    pub(super) data: Option<String>,
    pub(super) at: String,
}

/// Why a snapshot cannot be read.
pub(super) enum Unreadable {
    Damaged,
    Newer,
}

// The data stays text until each record is read, so the whole snapshot never exists as a tree.
#[derive(serde::Deserialize)]
pub(super) struct SnapshotRecord {
    pub(super) kind: String,
    pub(super) key: Vec<String>,
    #[serde(default)]
    pub(super) data: Option<Box<RawValue>>,
    pub(super) at: String,
}

pub(super) const STAGE: &str =
    "CREATE TEMP TABLE IF NOT EXISTS incoming (kind TEXT NOT NULL, record_key TEXT NOT NULL,
    data TEXT, changed_at TEXT NOT NULL, PRIMARY KEY (kind, record_key));
    DELETE FROM temp.incoming;";

pub(super) fn remote(record: SnapshotRecord) -> std::result::Result<Remote, Unreadable> {
    let at =
        time::OffsetDateTime::parse(&record.at, &time::format_description::well_known::Rfc3339)
            .map_err(|_| Unreadable::Damaged)?;
    // One format keeps the text comparison in `merge` in time order, and a time in the
    // future cannot outrank every later change.
    let at = iso_millis(SystemTime::from(at).min(SystemTime::now()));
    // The text stays as written: parsing it again could round a float and make equal
    // data look different. Valid JSON that starts with `{` is an object.
    let data = match record.data {
        None => None,
        Some(raw) if raw.get().starts_with('{') => Some(Box::<str>::from(raw).into_string()),
        Some(_) => return Err(Unreadable::Damaged),
    };
    let parts: Vec<&str> = record.key.iter().map(String::as_str).collect();
    Ok(Remote {
        kind: record.kind,
        key: key(&parts),
        data,
        at,
    })
}

/// Why streaming stopped: the snapshot itself, or the code receiving its records.
pub(super) enum Stop {
    Unreadable(Unreadable),
    Sink(Error),
}

/// Reads a snapshot one record at a time, so a large one is never held in memory whole.
pub(super) struct Stream<'a> {
    pub(super) sink: &'a mut dyn FnMut(Remote) -> Result<()>,
    pub(super) stop: &'a mut Option<Stop>,
}

impl<'de> serde::de::Visitor<'de> for Stream<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a GoonCave snapshot")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<(), A::Error> {
        use serde::de::Error as _;
        let mut format = false;
        while let Some(name) = map.next_key::<String>()? {
            match name.as_str() {
                "format" => {
                    // A newer format may store records differently; only its version can tell.
                    match map.next_value::<Value>()?.as_u64() {
                        Some(FORMAT) => format = true,
                        Some(newer) if newer > FORMAT => {
                            *self.stop = Some(Stop::Unreadable(Unreadable::Newer));
                            return Err(A::Error::custom("newer format"));
                        }
                        _ => return Err(A::Error::custom("unknown format")),
                    }
                }
                // Every snapshot written by GoonCave states its format before its records;
                // skipping records read first would lose them when this device writes back.
                "records" if !format => return Err(A::Error::custom("records before format")),
                "records" => {
                    map.next_value_seed(RecordList {
                        sink: &mut *self.sink,
                        stop: &mut *self.stop,
                    })?;
                }
                _ => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }
        if format {
            Ok(())
        } else {
            Err(A::Error::custom("missing format"))
        }
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Stream<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

pub(super) struct RecordList<'a> {
    pub(super) sink: &'a mut dyn FnMut(Remote) -> Result<()>,
    pub(super) stop: &'a mut Option<Stop>,
}

impl<'de> serde::de::Visitor<'de> for RecordList<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list of records")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<(), A::Error> {
        use serde::de::Error as _;
        while let Some(record) = seq.next_element::<SnapshotRecord>()? {
            let record = remote(record).map_err(|_| A::Error::custom("invalid record"))?;
            if let Err(error) = (self.sink)(record) {
                *self.stop = Some(Stop::Sink(error));
                return Err(A::Error::custom("stopped"));
            }
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for RecordList<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

/// Hands every record of a gzip snapshot to `sink`, in file order.
pub(super) fn parse_each(
    bytes: &[u8],
    sink: &mut dyn FnMut(Remote) -> Result<()>,
) -> std::result::Result<(), Stop> {
    use serde::de::DeserializeSeed;
    let mut stop = None;
    let reader = BufReader::new(GzDecoder::new(bytes).take(MAX_SNAPSHOT_BYTES + 1));
    let mut deserializer = serde_json::Deserializer::from_reader(reader);
    let result = Stream {
        sink,
        stop: &mut stop,
    }
    .deserialize(&mut deserializer)
    .and_then(|()| deserializer.end());
    match (result, stop) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(stop)) => Err(stop),
        (Err(error), None) => {
            eprintln!("Cannot read the sync file: {error}");
            Err(Stop::Unreadable(Unreadable::Damaged))
        }
    }
}

#[cfg(test)]
pub(super) fn parse(bytes: &[u8]) -> std::result::Result<Vec<Remote>, Unreadable> {
    let mut records = Vec::new();
    parse_each(bytes, &mut |record| {
        records.push(record);
        Ok(())
    })
    .map_err(|stop| match stop {
        Stop::Unreadable(reason) => reason,
        Stop::Sink(_) => unreachable!("collecting cannot fail"),
    })?;
    Ok(records)
}

/// Adds a record to the staged set; of a repeated key the newest record stays.
pub(super) fn stage(tx: &Connection, record: &Remote) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO temp.incoming (kind, record_key, data, changed_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, record_key) DO UPDATE SET data = excluded.data, changed_at = excluded.changed_at
         WHERE (excluded.changed_at, coalesce(excluded.data, '')) > (changed_at, coalesce(data, ''))",
    )?
    .execute(params![record.kind, record.key, record.data, record.at])?;
    Ok(())
}

/// A staged record is newer than the stored one with its key.
pub(super) const NEWER: &str =
    "(i.changed_at, coalesce(i.data, '')) > (s.changed_at, coalesce(s.data, ''))";
pub(super) const STAGED: &str =
    "temp.incoming i LEFT JOIN sync_records s ON s.kind = i.kind AND s.record_key = i.record_key";

/// Keeps every staged record newer than the stored one, waiting to be applied and to be sent.
pub(super) fn merge_staged(tx: &Connection) -> Result<()> {
    tx.execute(
        &format!(
            "INSERT OR IGNORE INTO sync_unsent (kind, record_key)
             SELECT i.kind, i.record_key FROM {STAGED} WHERE s.kind IS NULL OR {NEWER}"
        ),
        [],
    )?;
    tx.execute(
        &format!("INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
            SELECT i.kind, i.record_key, i.data, i.changed_at, 0 FROM {STAGED} WHERE s.kind IS NULL OR {NEWER}
            ON CONFLICT(kind, record_key) DO UPDATE SET data = excluded.data, changed_at = excluded.changed_at, applied = 0"),
        [],
    )?;
    tx.execute("DELETE FROM temp.incoming", [])?;
    Ok(())
}

/// More records than this travel in a new snapshot instead of a file with changes: about 1.5 MB
/// packed.
pub(super) const MAX_CHANGED: i64 = 50_000;

/// Files read from the folder, compared with the stored records.
pub(super) struct Incoming {
    /// The records newer than the stored ones.
    pub(super) newer: Vec<Remote>,
    /// Which of the files are damaged. Nothing of them is in `newer`.
    pub(super) damaged: Vec<usize>,
    /// Keys of the stored records the files lack or hold an older version of, at most one more
    /// than [`MAX_CHANGED`].
    pub(super) lacking: Vec<(String, String)>,
}

/// Compares the records in `files` together with the stored ones. They are staged in this
/// connection's temp database a record at a time, so only the newer records are held in memory.
/// Writes nothing else, so it runs on the background connection.
pub(super) fn compare_files(c: &Connection, files: &[Vec<u8>]) -> Result<Incoming> {
    c.execute_batch(STAGE)?;
    let mut damaged = Vec::new();
    for (index, bytes) in files.iter().enumerate() {
        c.execute_batch("SAVEPOINT file")?;
        match parse_each(bytes, &mut |record| stage(c, &record)) {
            Ok(()) => {}
            // What was read before the damage goes too: it was never checked whole.
            Err(Stop::Unreadable(Unreadable::Damaged)) => {
                c.execute_batch("ROLLBACK TO file")?;
                damaged.push(index);
            }
            Err(Stop::Unreadable(Unreadable::Newer)) => return Err(newer_format()),
            Err(Stop::Sink(error)) => return Err(error),
        }
        c.execute_batch("RELEASE file")?;
    }
    let newer = c
        .prepare(&format!(
            "SELECT i.kind, i.record_key, i.data, i.changed_at FROM {STAGED} WHERE s.kind IS NULL OR {NEWER}"
        ))?
        .query_map([], |r| {
            Ok(Remote {
                kind: r.get(0)?,
                key: r.get(1)?,
                data: r.get(2)?,
                at: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Incoming {
        newer,
        damaged,
        lacking: Vec::new(),
    })
}

/// Like [`compare_files`] for everything the folder holds, so what is missing there is known too.
pub(super) fn compare_folder(c: &Connection, files: &[Vec<u8>]) -> Result<Incoming> {
    let mut incoming = compare_files(c, files)?;
    incoming.lacking = c
        .prepare(&format!(
            "SELECT s.kind, s.record_key FROM sync_records s
             LEFT JOIN temp.incoming i ON i.kind = s.kind AND i.record_key = s.record_key
             WHERE i.kind IS NULL
               OR (NOT {NEWER} AND (s.changed_at <> i.changed_at OR s.data IS NOT i.data))
             LIMIT ?1"
        ))?
        .query_map([MAX_CHANGED + 1], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(incoming)
}

/// What this device owes the folder.
pub(super) enum Unsent {
    Nothing,
    Changes(Vec<u8>),
    /// More than [`MAX_CHANGED`] records.
    TooMany,
}

pub(super) fn unsent(c: &Connection) -> Result<Unsent> {
    let count: i64 = c.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM sync_unsent LIMIT ?1)",
        [MAX_CHANGED + 1],
        |r| r.get(0),
    )?;
    match count {
        0 => Ok(Unsent::Nothing),
        count if count > MAX_CHANGED => Ok(Unsent::TooMany),
        _ => pack(
            c,
            "SELECT s.kind, s.record_key, s.data, s.changed_at FROM sync_unsent u
             JOIN sync_records s ON s.kind = u.kind AND s.record_key = u.record_key
             ORDER BY u.kind, u.record_key",
        )
        .map(Unsent::Changes),
    }
}

pub(super) fn save_newer(c: &mut Connection, newer: Vec<Remote>) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for record in newer {
        save(
            &tx,
            &(record.kind, record.key),
            record.data.as_deref(),
            &record.at,
            false,
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn snapshot(c: &Connection) -> Result<Vec<u8>> {
    pack(
        c,
        "SELECT kind, record_key, data, changed_at FROM sync_records ORDER BY kind, record_key",
    )
}

/// Packs the records `query` reads.
fn pack(c: &Connection, query: &str) -> Result<Vec<u8>> {
    let mut statement = c.prepare(query)?;
    let mut rows = statement.query([])?;
    let mut pack = Pack::new()?;
    // Borrowed text: copying four strings per record allocated millions of times per upload.
    fn text<'a>(r: &'a rusqlite::Row, i: usize) -> Result<Option<&'a str>> {
        r.get_ref(i)?
            .as_str_or_null()
            .map_err(|e| Error::Storage(format!("invalid sync record: {e}")))
    }
    fn field<'a>(r: &'a rusqlite::Row, i: usize) -> Result<&'a str> {
        text(r, i)?.ok_or_else(|| Error::Storage("empty sync record field".into()))
    }
    while let Some(r) = rows.next()? {
        pack.push(field(r, 0)?, field(r, 1)?, text(r, 2)?, field(r, 3)?)?;
    }
    pack.finish()
}

/// Writes a snapshot record by record, so a large library is never held as one JSON tree.
pub(super) struct Pack {
    // Each record is many tiny writes; the encoder is slow at those.
    pub(super) out: std::io::BufWriter<GzEncoder<Vec<u8>>>,
    pub(super) first: bool,
}

#[derive(serde::Serialize)]
pub(super) struct PackedRecord<'a> {
    pub(super) at: &'a str,
    pub(super) data: Option<&'a RawValue>,
    pub(super) key: &'a RawValue,
    pub(super) kind: &'a str,
}

impl Pack {
    pub(super) fn new() -> Result<Self> {
        let mut out = std::io::BufWriter::with_capacity(
            1 << 16,
            // Level 3 takes a third of the default's time for a file about 10% larger.
            GzEncoder::new(Vec::new(), Compression::new(3)),
        );
        write!(out, r#"{{"format":{FORMAT},"records":["#)?;
        Ok(Self { out, first: true })
    }

    /// `key` and `data` are stored JSON text; text that is not JSON fails instead of producing
    /// a damaged snapshot.
    pub(super) fn push(
        &mut self,
        kind: &str,
        key: &str,
        data: Option<&str>,
        at: &str,
    ) -> Result<()> {
        let json = |raw, what| {
            serde_json::from_str::<&RawValue>(raw)
                .map_err(|e| Error::Storage(format!("invalid {what}: {e}")))
        };
        let record = PackedRecord {
            at,
            data: data.map(|raw| json(raw, "sync record")).transpose()?,
            key: json(key, "sync key")?,
            kind,
        };
        if !std::mem::take(&mut self.first) {
            self.out.write_all(b",")?;
        }
        serde_json::to_writer(&mut self.out, &record).map_err(|e| Error::Storage(e.to_string()))
    }

    pub(super) fn finish(mut self) -> Result<Vec<u8>> {
        self.out.write_all(b"]}")?;
        let encoder = self
            .out
            .into_inner()
            .map_err(|e| Error::Storage(e.error().to_string()))?;
        Ok(encoder.finish()?)
    }
}
