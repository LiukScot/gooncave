//! Checking a booru site payload before saving it.

use super::*;

pub(super) fn payload(
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Value> {
    let Json(v) = p.map_err(|_| {
        Error::Invalid("Send valid JSON with Content-Type application/json.".into())
    })?;
    if !v.is_object() {
        return Err(Error::Invalid("Send a site configuration object.".into()));
    }
    Ok(v)
}
pub(super) fn text(v: &Value, name: &str, max: usize, required: bool) -> Result<Option<String>> {
    let invalid = || Error::Invalid(format!("Enter a valid {name} (at most {max} characters)."));
    match v.get(name) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(s)) => {
            // A cookie copied from a page that wraps long lines arrives with line breaks inside.
            let s: String = if name == "sessionCookie" {
                s.chars().filter(|c| !c.is_control()).collect()
            } else {
                s.clone()
            };
            let s = s.trim();
            if s.chars().count() > max || (required && s.is_empty()) {
                return Err(invalid());
            }
            Ok((!s.is_empty()).then(|| s.to_owned()))
        }
        _ => Err(invalid()),
    }
}
/// Checks a site configuration the way the site form does: name, engine, address, credentials
/// and switches.
pub(crate) fn validate(v: &Value, creating: bool) -> Result<()> {
    text(v, "name", 100, creating)?;
    if creating || v.get("engine").is_some() {
        let e = text(v, "engine", 30, true)?.unwrap();
        if !ENGINES.contains(&e.as_str()) {
            return Err(Error::Invalid("Choose a supported booru engine.".into()));
        }
    }
    if creating || v.get("baseUrl").is_some() {
        let base = text(v, "baseUrl", 2000, true)?.unwrap();
        let url = booru_http::url(&base)?;
        if url.query().is_some() {
            return Err(Error::Invalid(
                "Enter the site's base address without query parameters.".into(),
            ));
        }
    }
    for (key, max) in [("username", 100), ("apiKey", 4096), ("sessionCookie", 8192)] {
        let value = text(v, key, max, false)?;
        if value
            .as_ref()
            .is_some_and(|s| s.chars().any(char::is_control))
        {
            return Err(Error::Invalid(format!(
                "{key} cannot contain line breaks or control characters."
            )));
        }
    }
    for key in [
        "enabled",
        "siteAutoSyncMidnight",
        "siteReverseSyncEnabled",
        "siteAutoFavEnabled",
    ] {
        if v.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(Error::Invalid(format!("{key} must be true or false.")));
        }
    }
    Ok(())
}
