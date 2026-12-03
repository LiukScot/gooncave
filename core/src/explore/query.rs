//! Reading Explore's query parameters.

use super::*;

pub(super) fn query_text<'a>(q: &'a QueryMap, key: &str, max: usize) -> Result<Option<&'a str>> {
    let value = q.get(key).map(String::as_str);
    if value.is_some_and(|s| s.chars().count() > max) {
        return Err(Error::Invalid(format!("{key} is too long.")));
    }
    Ok(value)
}
pub(super) fn number(q: &QueryMap, key: &str, default: usize, max: usize) -> Result<usize> {
    q.get(key)
        .map(|s| {
            s.parse::<usize>()
                .ok()
                .filter(|n| *n > 0 && *n <= max)
                .ok_or_else(|| Error::Invalid(format!("{key} must be from 1 through {max}.")))
        })
        .transpose()
        .map(|n| n.unwrap_or(default))
}
pub(super) fn options(q: &QueryMap) -> Result<Search> {
    let mut s = Search::default();
    s.tags = query_text(q, "tags", 500)?
        .unwrap_or("")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    s.sort = q.get("sort").cloned().unwrap_or(s.sort);
    if !["new", "hot", "popular"].contains(&s.sort.as_str()) {
        return Err(Error::Invalid("Choose New, Hot or Popular.".into()));
    }
    s.window = q.get("window").cloned().unwrap_or(s.window);
    if !["day", "week", "month", "year", "all"].contains(&s.window.as_str()) {
        return Err(Error::Invalid("Choose a supported calendar period.".into()));
    }
    if let Some(d) = q.get("date") {
        s.date = booru_engines::date(d)?;
    }
    s.page = number(q, "page", 1, 1000)?;
    s.limit = number(q, "limit", 40, 100)?;
    Ok(s)
}
pub(super) async fn require_site(db: &Database, q: &QueryMap) -> Result<Option<Site>> {
    let id = query_text(q, "siteId", 100)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Invalid("Choose a site.".into()))?;
    boorus::site(db, id.into()).await
}
pub(super) fn remote_id(q: &QueryMap, name: &str) -> Result<String> {
    booru_engines::id(&json!(
        query_text(q, name, 50)?.ok_or_else(|| Error::Invalid(format!("Supply {name}.")))?
    ))
    .map_err(|_| Error::Invalid(format!("Supply a valid {name}.")))
}
