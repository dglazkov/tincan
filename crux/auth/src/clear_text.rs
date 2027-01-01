//! Which URLs may carry a credential (crux#733): `http://` and `ws://` are for this machine alone (`127.0.0.1`,
//! `[::1]` or `localhost`), as any other host could have the credential read on the way. Nor may the keys that say
//! who signed a token come over any other, as they could be changed on the way (crux#748).
//!
//! `google`, `ship` and `auth` each hold this file, byte for byte, as `ship` and `auth` are built where no other part
//! of crux is (crux#738). Edit `google`'s and copy it to theirs: crux's `parts` test fails while they differ.

/// Why `url` may carry no credential, or None where it may. It judges the URL as `reqwest` reads it, so no spelling
/// (`HTTP://`, a tab, a `\`) passes that the request then takes another way.
pub fn refused(url: &str) -> Option<String> {
    match reqwest::Url::parse(url) {
        Ok(read) => clear_text(read.as_str()),
        Err(e) => Some(format!("is not a URL: {e}")),
    }
}

/// Why `url` may carry no credential, where its scheme is in clear text and its host is not this machine.
pub fn clear_text(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme {
        "http" => "https",
        "ws" => "wss",
        _ => return None,
    };
    let authority = rest.split('/').next().unwrap_or("");
    (!is_loopback_authority(authority)).then(|| {
        format!("may use {scheme}:// only for 127.0.0.1, [::1] or localhost; use {secure}://")
    })
}

/// Whether `authority` (`host` or `host:port`, no userinfo) names this machine: `127.0.0.1`,
/// `[::1]` or `localhost`, with at most a numeric port.
pub fn is_loopback_authority(authority: &str) -> bool {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, after)) => (&authority[..inner.len() + 2], after),
            None => return false,
        }
    } else {
        match authority.split_once(':') {
            Some((host, _)) => (host, &authority[host.len()..]),
            None => (authority, ""),
        }
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    port_ok && (host == "127.0.0.1" || host == "[::1]" || host.eq_ignore_ascii_case("localhost"))
}
