//! Signed media links: the device key and checking a link before proxying it.

use super::*;

pub(crate) async fn media_key(db: &Database) -> Result<Vec<u8>> {
    db.call(|c| {
        let tx = c.transaction()?;
        let saved: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key='core.booru_media_key'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let key =
            saved.unwrap_or_else(|| format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4()));
        tx.execute(
            "INSERT OR IGNORE INTO meta (key,value) VALUES ('core.booru_media_key',?1)",
            [&key],
        )?;
        tx.commit()?;
        Ok(key.into_bytes())
    })
    .await
}
pub(super) fn signature(key: &[u8], site_id: &str, url: &str) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::sign(&key, format!("{site_id}\0{url}").as_bytes())
        .as_ref()
        .to_vec()
}
pub(crate) fn signed(key: &[u8], site_id: &str, value: &Value) -> Value {
    let Some(raw) = value.as_str() else {
        return Value::Null;
    };
    let sig: String = signature(key, site_id, raw)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let extension = Url::parse(raw)
        .ok()
        .and_then(|u| u.path().rsplit('.').next().map(str::to_lowercase))
        .filter(|s| {
            [
                "jpg", "jpeg", "png", "gif", "webp", "avif", "mp4", "webm", "m4v", "mov",
            ]
            .contains(&s.as_str())
        })
        .unwrap_or_else(|| "bin".into());
    let mut path = Url::parse(&format!("http://localhost/explore/media/file.{extension}")).unwrap();
    path.query_pairs_mut()
        .append_pair("siteId", site_id)
        .append_pair("u", raw)
        .append_pair("s", &sig);
    json!(format!("{}?{}", path.path(), path.query().unwrap()))
}
/// The 32 signature bytes of a 64-digit hex `s` parameter.
pub(super) fn signature_bytes(sig: &str) -> Option<Vec<u8>> {
    if sig.len() != 64 || !sig.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&sig[i..i + 2], 16).ok())
        .collect()
}
pub(super) fn verified(key: &[u8], site_id: &str, url: &str, sig: &[u8]) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::verify(&key, format!("{site_id}\0{url}").as_bytes(), sig).is_ok()
}
/// The site and remote address of a `/explore/media` link this core signed with `key`;
/// `None` for any other link.
pub(crate) fn verified_media(key: &[u8], link: &str) -> Option<(String, String)> {
    let url = Url::parse("http://localhost/").ok()?.join(link).ok()?;
    if url.path() != "/explore/media" && !url.path().starts_with("/explore/media/") {
        return None;
    }
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let (site, raw) = (q.get("siteId")?, q.get("u")?);
    verified(key, site, raw, &signature_bytes(q.get("s")?)?).then(|| (site.clone(), raw.clone()))
}
