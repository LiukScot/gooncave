//! Downloading the e621 export and paging Danbooru's API.

use super::*;

pub(super) async fn response(client: &Client, url: Url) -> Result<reqwest::Response> {
    for attempt in 0..=RETRIES.len() {
        let response = client.get(url.clone()).send().await;
        match response {
            Ok(r) if r.status().is_success() => return Ok(r),
            Ok(r)
                if r.status().as_u16() == 429
                    || [500, 502, 503, 504, 520, 521, 522, 523, 524]
                        .contains(&r.status().as_u16()) =>
            {
                if attempt == RETRIES.len() {
                    return Err(invalid(format!("{} returned {}", url.path(), r.status())));
                }
            }
            Ok(r) => return Err(invalid(format!("{} returned {}", url.path(), r.status()))),
            Err(e) => {
                if attempt == RETRIES.len() {
                    return Err(invalid(e.without_url()));
                }
            }
        }
        let Some(&delay) = RETRIES.get(attempt) else {
            unreachable!("the last attempt returns above")
        };
        tokio::time::sleep(Duration::from_secs(delay)).await;
    }
    unreachable!()
}

pub(super) async fn json_page(client: &Client, url: Url) -> Result<Vec<Value>> {
    let mut response = response(client, url).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| invalid(e.without_url()))?
    {
        if bytes.len() + chunk.len() > MAX_JSON_BYTES {
            return Err(invalid("API page exceeds the size limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
    value
        .as_array()
        .cloned()
        .ok_or_else(|| invalid("API page is not an array"))
}

pub(super) async fn download(
    client: &Client,
    export: &str,
    name: &str,
    directory: &Path,
) -> Result<std::path::PathBuf> {
    let url = Url::parse(&format!("{export}/{name}.csv.gz")).map_err(invalid)?;
    let mut response = response(client, url).await?;
    let path = directory.join(format!("{name}.csv.gz"));
    let mut file = tokio::fs::File::create(&path).await?;
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| invalid(e.without_url()))?
    {
        size += chunk.len() as u64;
        if size > MAX_EXPORT_BYTES {
            return Err(invalid("export exceeds the download size limit"));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(path)
}

pub(super) fn pair(row: &Value) -> Result<(String, String)> {
    let a = row
        .get("antecedent_name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing antecedent_name"))?;
    let b = row
        .get("consequent_name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing consequent_name"))?;
    Ok((a.into(), b.into()))
}

pub(super) fn usable_pair(a: &str, b: &str, alias: bool) -> Option<(String, String)> {
    if tags::normalize(a) != a || (alias && tags::unusable(b)) {
        return None;
    }
    let b = tags::normalize(b);
    (!a.is_empty() && !b.is_empty() && a != b).then(|| (a.into(), b))
}

pub(super) async fn relations(
    client: &Client,
    base: &str,
    name: &str,
) -> Result<Vec<(String, String)>> {
    let mut rows = Vec::new();
    let mut cursor = None;
    loop {
        let mut url = Url::parse(&format!("{base}/{name}.json")).map_err(invalid)?;
        url.query_pairs_mut()
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("search[status]", "active")
            .append_pair("only", "id,antecedent_name,consequent_name");
        if let Some(id) = cursor {
            url.query_pairs_mut().append_pair("page", &format!("b{id}"));
        }
        let page = json_page(client, url).await?;
        if page.len() > PAGE_SIZE {
            return Err(invalid("oversized relation page"));
        }
        let mut next = None;
        for row in &page {
            let id = row
                .get("id")
                .and_then(Value::as_i64)
                .filter(|id| *id > 0)
                .ok_or_else(|| invalid("invalid relation id"))?;
            if next.is_some_and(|previous| id >= previous)
                || cursor.is_some_and(|cursor| id >= cursor)
            {
                return Err(invalid("relation cursor did not advance"));
            }
            next = Some(id);
            rows.push(pair(row)?);
        }
        if rows.len() > MAX_RELATION_ROWS {
            return Err(invalid("relation table exceeds the supported size"));
        }
        if page.len() < PAGE_SIZE {
            return Ok(rows);
        }
        cursor = next;
    }
}
