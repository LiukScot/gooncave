//! Reading the exports into a staged vocabulary and applying it.

use super::*;

pub(super) fn category(code: &str, e621: bool) -> Option<&'static str> {
    match code {
        "0" => Some("general"),
        "1" => Some("artist"),
        "3" => Some("copyright"),
        "4" => Some("character"),
        "5" => Some(if e621 { "species" } else { "meta" }),
        "7" if e621 => Some("meta"),
        "8" if e621 => Some("lore"),
        _ => None,
    }
}

pub(super) fn csv_rows(
    reader: impl Read,
    required: &[&str],
    mut apply: impl FnMut(&csv::StringRecord, &[usize]) -> Result<()>,
) -> Result<()> {
    let mut reader = csv::Reader::from_reader(reader);
    let header = reader.headers().map_err(invalid)?.clone();
    let indexes = required
        .iter()
        .map(|name| {
            header
                .iter()
                .position(|h| h == *name)
                .ok_or_else(|| invalid(format!("missing CSV column {name}")))
        })
        .collect::<Result<Vec<_>>>()?;
    for row in reader.records() {
        let row = row.map_err(invalid)?;
        apply(&row, &indexes)?;
    }
    if reader.position().byte() > MAX_EXPORT_BYTES * 4 {
        return Err(invalid("decompressed export exceeds the size limit"));
    }
    Ok(())
}

pub(super) fn read_export(path: &Path) -> Result<impl Read> {
    // Bound the decompressed stream as well as the compressed download.
    Ok(GzDecoder::new(std::fs::File::open(path)?).take(MAX_EXPORT_BYTES * 4 + 1))
}

pub(super) fn closure(direct: &Graph) -> Graph {
    let mut result = Graph::new();
    for tag in direct.keys() {
        let mut seen = BTreeSet::new();
        let mut pending = vec![tag.clone()];
        while let Some(current) = pending.pop() {
            for parent in direct.get(&current).into_iter().flatten() {
                if parent != tag && seen.insert(parent.clone()) {
                    pending.push(parent.clone());
                }
            }
        }
        result.insert(tag.clone(), seen);
    }
    result
}

pub(super) fn stage(
    directory: &Path,
    dan_aliases: Vec<(String, String)>,
    dan_implications: Vec<(String, String)>,
) -> Result<()> {
    let mut c = Connection::open(directory.join("vocabulary.sqlite"))?;
    c.execute_batch("CREATE TABLE tag_aliases (antecedent TEXT PRIMARY KEY,consequent TEXT NOT NULL,source TEXT NOT NULL);
        CREATE TABLE tag_implications (tag TEXT NOT NULL,implied TEXT NOT NULL,PRIMARY KEY(tag,implied));
        CREATE TABLE tag_categories (tag TEXT PRIMARY KEY,category TEXT NOT NULL);")?;
    let tx = c.transaction()?;
    let mut claimed = HashSet::new();
    csv_rows(
        read_export(&directory.join("tag_aliases.csv.gz"))?,
        &["status", "antecedent_name", "consequent_name"],
        |r, i| {
            if &r[i[0]] == "active" {
                if let Some((a, b)) = usable_pair(&r[i[1]], &r[i[2]], true) {
                    claimed.insert(a.clone());
                    claimed.insert(b.clone());
                    tx.execute(
                        "INSERT OR IGNORE INTO tag_aliases VALUES (?1,?2,'e621')",
                        params![a, b],
                    )?;
                }
            }
            Ok(())
        },
    )?;
    for (a, b) in dan_aliases {
        if let Some((a, b)) = usable_pair(&a, &b, true) {
            if !claimed.contains(&a) {
                tx.execute(
                    "INSERT OR IGNORE INTO tag_aliases VALUES (?1,?2,'danbooru')",
                    params![a, b],
                )?;
            }
        }
    }
    let mut direct = Graph::new();
    csv_rows(
        read_export(&directory.join("tag_implications.csv.gz"))?,
        &["status", "antecedent_name", "consequent_name"],
        |r, i| {
            if &r[i[0]] == "active" {
                if let Some((a, b)) = usable_pair(&r[i[1]], &r[i[2]], false) {
                    direct.entry(a).or_default().insert(b);
                }
            }
            Ok(())
        },
    )?;
    for (a, b) in dan_implications {
        if let Some((a, b)) = usable_pair(&a, &b, false) {
            direct.entry(a).or_default().insert(b);
        }
    }
    {
        let mut insert = tx.prepare("INSERT INTO tag_implications VALUES (?1,?2)")?;
        for (tag, parents) in closure(&direct) {
            for parent in parents {
                insert.execute(params![tag, parent])?;
            }
        }
    }
    {
        let mut insert = tx.prepare("INSERT OR IGNORE INTO tag_categories VALUES (?1,?2)")?;
        csv_rows(
            read_export(&directory.join("tags.csv.gz"))?,
            &["name", "category", "post_count"],
            |r, i| {
                let name = &r[i[0]];
                let count = r[i[2]].parse::<i64>().map_err(invalid)?;
                if count > 0 && tags::normalize(name) == name {
                    if let Some(category) = category(&r[i[1]], true) {
                        insert.execute(params![name, category])?;
                    }
                }
                Ok(())
            },
        )?;
    }
    for table in ["tag_aliases", "tag_implications", "tag_categories"] {
        let count: i64 =
            tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        if count == 0 {
            return Err(invalid(format!("empty {table} export")));
        }
    }
    tx.commit()?;
    Ok(())
}

pub(super) async fn categories(
    client: &Client,
    danbooru: &str,
    names: Vec<String>,
) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < names.len() {
        let mut end = start;
        let mut cost = 0;
        while end < names.len() && end - start < PAGE_SIZE {
            let encoded =
                Url::parse_with_params(danbooru, [("n", &names[end])]).map_err(invalid)?;
            let bytes = encoded.query().unwrap_or("").len() + 3;
            if cost + bytes > NAME_BUDGET {
                if end == start {
                    return Err(invalid("tag name exceeds URL budget"));
                }
                break;
            }
            cost += bytes;
            end += 1;
        }
        let mut url = Url::parse(&format!("{danbooru}/tags.json")).map_err(invalid)?;
        url.query_pairs_mut()
            .append_pair("limit", &(end - start).to_string())
            .append_pair("only", "name,category,post_count")
            .append_pair("search[name_comma]", &names[start..end].join(","));
        for row in json_page(client, url).await? {
            let name = row
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("invalid category name"))?;
            let code = row
                .get("category")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid("invalid category code"))?;
            let count = row
                .get("post_count")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid("invalid category post count"))?;
            if count > 0 && tags::normalize(name) == name {
                if let Some(cat) = category(&code.to_string(), false) {
                    if cat != "general" {
                        found.push((name.into(), cat.into()));
                    }
                }
            }
        }
        start = end;
    }
    Ok(found)
}

pub(super) fn apply(c: &mut Connection, path: &Path, imported_from: &str) -> Result<()> {
    c.execute(
        "ATTACH DATABASE ?1 AS vocabulary",
        [path.to_string_lossy().as_ref()],
    )?;
    let result: Result<()> = (|| {
        let tx = c.transaction()?;
        tx.execute(
            "DELETE FROM tag_aliases WHERE source IN ('e621','danbooru')",
            [],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO tag_aliases SELECT * FROM vocabulary.tag_aliases",
            [],
        )?;
        tx.execute("DELETE FROM tag_implications", [])?;
        tx.execute(
            "INSERT INTO tag_implications SELECT * FROM vocabulary.tag_implications",
            [],
        )?;
        tx.execute("DELETE FROM tag_categories", [])?;
        tx.execute(
            "INSERT INTO tag_categories SELECT * FROM vocabulary.tag_categories",
            [],
        )?;
        let names = {
            let mut s = tx.prepare("SELECT DISTINCT tag FROM file_tags")?;
            let rows = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for tag in names {
            let canonical = tags::canonical(&tx, &tag)?;
            tx.execute(
                "UPDATE file_tags SET canonical_tag=?1 WHERE tag=?2 AND canonical_tag<>?1",
                params![canonical, tag],
            )?;
        }
        tx.execute("UPDATE file_tags SET category=(SELECT category FROM tag_categories WHERE tag=file_tags.tag)
            WHERE source<>'MANUAL' AND category='general' AND EXISTS(SELECT 1 FROM tag_categories WHERE tag=file_tags.tag AND category<>'general')",[])?;
        tx.execute(&format!("INSERT INTO tag_db_meta (key,value) VALUES ('imported_at',{NOW}) ON CONFLICT(key) DO UPDATE SET value=excluded.value"),[])?;
        set_meta(&tx, "import_version", VERSION)?;
        set_meta(&tx, "state", "ready")?;
        set_meta(&tx, "imported_from", imported_from)?;
        tx.execute(
            "DELETE FROM tag_db_meta WHERE key IN ('failures','error')",
            [],
        )?;
        tx.commit()?;
        Ok(())
    })();
    let detached = c.execute_batch("DETACH DATABASE vocabulary");
    result?;
    detached?;
    Ok(())
}
