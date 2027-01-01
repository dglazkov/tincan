//! What keeps a credential off the network in clear text and out of an error's words (crux#733): one host guard and
//! one redactor for every client that sends a key or a token (`vertex`, `store`, `live`, `decisions`, and `auth`'s
//! own sign-in, crux#738). `ship` and `auth`, which take no other part, each have their own copy of
//! `clear_text.rs`.
//!
//! `http://` and `ws://` are for this machine alone (`127.0.0.1`, `[::1]` or `localhost`): any other host could have
//! the credential read on the way, so it is refused before a token is fetched or a connection made.

use serde_json::Value;

pub use crate::clear_text::is_loopback_authority;
use crate::clear_text::{clear_text, refused};
use crate::{redact_text_secrets, redact_url_str, Error};

/// A credential-carrying client's host, trimmed, without its trailing `/`: one of `allowed_schemes` (`https://`), no
/// userinfo, query, fragment or whitespace, and in clear text only on this machine. The error is a sentence that
/// begins with `label`, for the caller's own error type.
pub fn normalize_host(raw: &str, label: &str, allowed_schemes: &[&str]) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    if trimmed.contains(['?', '#']) || trimmed.chars().any(char::is_whitespace) {
        return Err(format!(
            "{label} cannot contain query, fragment, or whitespace"
        ));
    }
    if !allowed_schemes
        .iter()
        .any(|scheme| trimmed.starts_with(scheme))
    {
        return Err(format!(
            "{label} must start with one of {}",
            allowed_schemes.join(" or ")
        ));
    }
    if trimmed
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split('/').next().unwrap_or("").contains('@'))
    {
        return Err(format!("{label} cannot contain userinfo"));
    }
    match clear_text(trimmed) {
        Some(why) => Err(format!("{label} {why}")),
        None => Ok(trimmed.to_string()),
    }
}

/// Refuses to send a credential to `url` where it would go in clear text to another machine, as
/// `clear_text::refused` judges it.
pub fn refuse_clear_text(url: &str, label: &str) -> Result<(), Error> {
    match refused(url) {
        Some(why) => Err(Error::Unreached(format!(
            "{label} {why} ({})",
            redact_url_str(url)
        ))),
        None => Ok(()),
    }
}

/// Redacts `secrets` from an error body as written and, where it is JSON, from each of its strings
/// as parsed, so a secret spelled with `\u` escapes does not come back whole once summarized. A
/// body whose parsed strings hold no secret is returned as written, not re-serialized.
pub fn redact_body_secrets(body: &str, secrets: &[&str]) -> String {
    let redacted = redact_text_secrets(body, secrets);
    let Ok(parsed) = serde_json::from_str::<Value>(&redacted) else {
        return redacted;
    };
    let mut value = parsed.clone();
    redact_json_strings(&mut value, secrets);
    if value == parsed {
        return redacted;
    }
    serde_json::to_string(&value).unwrap_or(redacted)
}

fn redact_json_strings(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::String(text) => *text = redact_text_secrets(text, secrets),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_strings(item, secrets)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| redact_json_strings(field, secrets)),
        _ => {}
    }
}
