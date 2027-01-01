//! Who may sign in to a product through Firebase (`nerd guide firebase`): the addresses, the
//! domains and the providers the product names, and no one else.
//!
//! The page signs in through Firebase, and sends the ID token Firebase gives it. The server takes
//! it only where Google's key signed it (RS256, by the `kid` it names, from the keys Firebase
//! publishes, read by one request at a time however many tokens wait on it, again at most once per
//! minute for a `kid` not yet seen, and not for 5 seconds after a read failed), for the product's
//! Firebase project (`aud`, `iss`), not lapsed, for a verified address the product lets in, signed
//! in with a provider it names. An address is let in where the product lists it, or where it ends
//! in `@` and a domain the product names ([`Auth::with_domains`]), in any case: `glazkov.com` lets
//! in `x@glazkov.com`, and not `x@sub.glazkov.com` nor `x@evilglazkov.com`. It answers with a
//! session: a random name in a `__Host-` cookie only the server can read back, keeping the address
//! it was opened for ([`Auth::open_for`], [`Auth::address`], crux#864; [`Auth::open`] stays for a
//! project that gives none), which lapses after the time the product gives, or when the instance
//! stops.
//!
//! Where a product needs more of a token than its address, [`Auth::admit`] gives its claims (its
//! uid, its provider and the rest), and [`Auth::verify`] gives them for a token of anyone's, as a
//! machine's custom sign-in, for the product to judge itself (crux#81, for nerd's tracker).
//!
//! Lifted from blog's private page (crux#4), where it let in one `ADMIN_EMAIL`; the domains are
//! grocery-run's, which lets in anyone Google says has a verified @glazkov.com address (crux#72).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use tokio::sync::watch;

mod clear_text;

/// How long Firebase's keys stand before a routine re-fetch.
const KEYS_TTL: Duration = Duration::from_secs(3600);

/// Minimum interval between outbound key fetches triggered by an unknown `kid`.
const UNKNOWN_KID_COOLDOWN: Duration = Duration::from_secs(60);

/// How long after a failed key fetch, with no keys that stand, tokens are refused without another
/// (crux#758): so long at most is a good token refused once the keys can be read again, and one
/// fetch in so long is the most forged tokens cause while they cannot.
const FAILED_FETCH_BACKOFF: Duration = Duration::from_secs(5);

/// What time it is: the machine's, but in the tests.
type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The keys Firebase signs ID tokens with, as JWKs.
pub const KEYS: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";

/// What a product lets in, and how its sessions go.
#[derive(Clone, Debug)]
pub struct Config {
    /// The Firebase project the tokens are for.
    pub project: String,
    /// The addresses let in, in any case; none, and no domain ([`Auth::with_domains`]), lets no one
    /// in.
    pub addresses: Vec<String>,
    /// The sign-in providers let in, as Firebase names them (`google.com`, `password`, …).
    pub providers: Vec<String>,
    /// The session's cookie: it must begin `__Host-`, so that it is the site's alone, sent over
    /// HTTPS only.
    pub cookie: String,
    /// How long a session stands.
    pub session: Duration,
    /// Where Firebase's keys are read: [`KEYS`], but for a test's stand-in. In clear text (`http://`) only from
    /// this machine (`127.0.0.1`, `[::1]` or `localhost`): from any other, whoever is on the way could put a key of
    /// their own among them, so no token is let in (crux#748).
    pub keys_url: String,
}

#[derive(Deserialize, Clone)]
struct Jwk {
    kid: String,
    n: String,
    e: String,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

/// A token's claims, once Google's key signed it for the product's project and it has not lapsed
/// ([`Auth::verify`]): those Firebase writes for every sign-in, and all of them as they came,
/// a custom sign-in's own among them.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    /// Its `sub`: the user's uid, or the uid a custom sign-in gave.
    pub uid: String,
    /// Its `email`, empty where it has none, as a custom sign-in's.
    pub email: String,
    pub email_verified: bool,
    /// Its `firebase.sign_in_provider`: `google.com`, `password`, `custom`, …; empty where it has none.
    pub provider: String,
    /// Every claim, as the token has it.
    pub claims: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    email_verified: bool,
    #[serde(default)]
    firebase: Firebase,
}

#[derive(Deserialize, Default)]
struct Firebase {
    #[serde(default)]
    sign_in_provider: String,
}

/// Why a token was refused, to say to the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// Not a token Firebase signed for this project, or one that has lapsed.
    Invalid(String),
    /// A good token, for someone the product does not let in.
    NotLetIn,
    /// The server knows no one to let in, or cannot read the keys.
    Unready(String),
}

/// What a key fetch came to, None until it ends.
type Fetched = Option<Result<Vec<Jwk>, Refused>>;

#[derive(Default)]
struct KeyCache {
    cached: Option<(Vec<Jwk>, Instant)>,
    unknown_refresh_at: Option<Instant>,
    /// Why the last fetch failed, and when, where it did.
    failed: Option<(Refused, Instant)>,
    /// The fetch now going, which every token that needs one waits on (crux#758).
    fetching: Option<watch::Receiver<Fetched>>,
    /// The kids that fetch was asked for while no keys stood.
    wanted: Vec<String>,
}

/// Firebase's keys: where they are read, and those held.
struct Keys {
    url: String,
    client: reqwest::Client,
    clock: Clock,
    cache: Mutex<KeyCache>,
}

struct Session {
    at: Instant,
    address: Option<String>,
}

pub struct Auth {
    config: Config,
    domains: Vec<String>,
    clock: Clock,
    keys: Arc<Keys>,
    sessions: Mutex<HashMap<String, Session>>,
}

impl Keys {
    /// Reads the keys Firebase publishes now.
    async fn read(&self) -> Result<Vec<Jwk>, Refused> {
        let fail = |e: String| Refused::Unready(format!("Firebase's keys: {e}"));
        if let Some(why) = clear_text::refused(&self.url) {
            return Err(fail(format!("keys_url {why}")));
        }
        let r = self
            .client
            .get(&self.url)
            .send()
            .await
            .map_err(|e| fail(e.to_string()))?;
        if !r.status().is_success() {
            return Err(fail(r.status().to_string()));
        }
        let body = r.bytes().await.map_err(|e| fail(e.to_string()))?;
        let jwks: Jwks = serde_json::from_slice(&body).map_err(|e| fail(e.to_string()))?;
        Ok(jwks.keys)
    }

    /// Starts the one fetch, as a task of its own: a caller that goes away, as when its request is
    /// dropped, does not stop it, so tokens sent and dropped can neither start fetch after fetch nor
    /// use up a cooldown with none made. `cache` is this one's, locked, with no fetch going.
    fn start(self: &Arc<Self>, cache: &mut KeyCache) -> watch::Receiver<Fetched> {
        let (tx, rx) = watch::channel(None);
        cache.fetching = Some(rx.clone());
        let going = Going(self.clone());
        tokio::spawn(async move {
            let keys = going.0.clone();
            let result = keys.read().await;
            {
                let now = (keys.clock)();
                let mut cache = keys.cache.lock().unwrap();
                match &result {
                    Ok(read) => {
                        // Fresh keys lack a kid asked for: start the cooldown here, under the lock that
                        // stores them, so that no unknown kid finds them with no cooldown begun.
                        let wanted = std::mem::take(&mut cache.wanted);
                        if wanted.iter().any(|kid| read.iter().all(|k| k.kid != *kid)) {
                            cache.unknown_refresh_at = Some(now);
                        }
                        cache.cached = Some((read.clone(), now));
                    }
                    Err(why) => cache.failed = Some((why.clone(), now)),
                }
            }
            drop(going);
            tx.send_replace(Some(result));
        });
        rx
    }

    /// Finds `kid` in the keys held, while they stand ([`KEYS_TTL`]). Where it is not in them, or
    /// none stand, it waits on the fetch going, or starts one: for a `kid` not in keys that stand at
    /// most once per [`UNKNOWN_KID_COOLDOWN`], and where none stand not for [`FAILED_FETCH_BACKOFF`]
    /// after one failed. Keys that no longer stand are never used, whatever a fetch comes to.
    async fn find(self: &Arc<Self>, kid: &str) -> Result<Option<Jwk>, Refused> {
        let of = |keys: &[Jwk]| keys.iter().find(|k| k.kid == kid).cloned();
        loop {
            // The lock is held in this block alone, never across an await.
            let (mut fetch, stand, started) = {
                let now = (self.clock)();
                let within = |at: Instant, time| now.saturating_duration_since(at) < time;
                let mut cache = self.cache.lock().unwrap();
                let held = cache.cached.as_ref();
                let held = held.filter(|(_, at)| within(*at, KEYS_TTL));
                let stand = held.is_some();
                if let Some(found) = held.and_then(|(keys, _)| of(keys)) {
                    return Ok(Some(found));
                }
                if let Some(going) = cache.fetching.clone() {
                    if !stand {
                        cache.wanted.push(kid.to_owned());
                    }
                    (going, stand, false)
                } else if stand {
                    // Firebase changes its keys every few days: a kid not yet seen may be a new one,
                    // but rate-limit forced refreshes so unknown kids cannot trigger outbound
                    // amplification.
                    let last = cache.unknown_refresh_at;
                    if last.is_some_and(|at| within(at, UNKNOWN_KID_COOLDOWN)) {
                        return Ok(None);
                    }
                    cache.unknown_refresh_at = Some(now);
                    (self.start(&mut cache), stand, true)
                } else {
                    if let Some((why, at)) = &cache.failed {
                        if within(*at, FAILED_FETCH_BACKOFF) {
                            return Err(why.clone());
                        }
                    }
                    cache.wanted.push(kid.to_owned());
                    (self.start(&mut cache), stand, true)
                }
            };
            let fetched = match fetch.wait_for(Option::is_some).await {
                Ok(fetched) => fetched.clone(),
                Err(_) => None,
            };
            match fetched {
                Some(Ok(keys)) => return Ok(of(&keys)),
                // Keys stand, `kid` is not in them, and the fetch was another token's: this one is
                // told what it would be a moment later, inside the cooldown.
                Some(Err(_)) if stand && !started => return Ok(None),
                Some(Err(why)) => return Err(why),
                // The fetch ended with no answer, as when the runtime it ran on did: look again.
                None => {}
            }
        }
    }
}

/// The fetch going, cleared when its task ends, however it does.
struct Going(Arc<Keys>);

impl Drop for Going {
    fn drop(&mut self) {
        if let Ok(mut cache) = self.0.cache.lock() {
            cache.fetching = None;
            cache.wanted.clear();
        }
    }
}

impl Auth {
    /// Panics where the cookie's name does not begin `__Host-`.
    pub fn new(config: Config) -> Auth {
        Auth::with_clock(config, Arc::new(Instant::now))
    }

    fn with_clock(mut config: Config, clock: Clock) -> Auth {
        assert!(
            config.cookie.starts_with("__Host-") && config.cookie.len() > "__Host-".len(),
            "the session's cookie is named __Host-NAME, not {:?}",
            config.cookie
        );
        config.addresses = config
            .addresses
            .iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty())
            .collect();
        let keys = Arc::new(Keys {
            url: config.keys_url.clone(),
            // A redirect is not followed: it could lead to clear text that `read` never judged (crux#748).
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
            clock: clock.clone(),
            cache: Mutex::new(KeyCache::default()),
        });
        Auth {
            config,
            domains: Vec::new(),
            clock,
            keys,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Lets in, beside the listed addresses, every verified address of each domain (`glazkov.com`,
    /// or `@glazkov.com`), in any case: only the domain itself, not one under it. A method, not a
    /// field of [`Config`], so that a `Config` built before it builds as it did.
    pub fn with_domains<D: AsRef<str>>(mut self, domains: impl IntoIterator<Item = D>) -> Auth {
        self.domains = domains
            .into_iter()
            .map(|d| {
                d.as_ref()
                    .trim()
                    .trim_start_matches('@')
                    .to_ascii_lowercase()
            })
            .filter(|d| !d.is_empty())
            .collect();
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The domains let in, as [`Auth::with_domains`] named them.
    pub fn domains(&self) -> &[String] {
        &self.domains
    }

    /// Whether the address is listed, or of a domain named.
    fn lets_in(&self, email: &str) -> bool {
        let email = email.to_ascii_lowercase();
        if self.config.addresses.contains(&email) {
            return true;
        }
        email.rsplit_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && self.domains.iter().any(|d| d == domain)
        })
    }

    /// The token's claims, where Google's key signed it (RS256, by its `kid`) for the product's
    /// project, and it has not lapsed: whoever it is for, as this says nothing of who is let in
    /// ([`Auth::admit`]).
    pub async fn verify(&self, token: &str) -> Result<Token, Refused> {
        let header =
            jsonwebtoken::decode_header(token).map_err(|e| Refused::Invalid(e.to_string()))?;
        if header.alg != Algorithm::RS256 {
            return Err(Refused::Invalid(format!("signed with {:?}", header.alg)));
        }
        let kid = header
            .kid
            .ok_or_else(|| Refused::Invalid("no kid".into()))?;
        let key = self
            .keys
            .find(&kid)
            .await?
            .ok_or_else(|| Refused::Invalid(format!("no key {kid}")))?;
        let key = DecodingKey::from_rsa_components(&key.n, &key.e)
            .map_err(|e| Refused::Invalid(e.to_string()))?;
        let project = &self.config.project;
        let mut v = Validation::new(Algorithm::RS256);
        v.set_audience(&[project]);
        v.set_issuer(&[format!("https://securetoken.google.com/{project}")]);
        v.set_required_spec_claims(&["exp", "iat", "sub", "aud", "iss"]);
        v.leeway = 60;
        let claims =
            jsonwebtoken::decode::<serde_json::Map<String, serde_json::Value>>(token, &key, &v)
                .map_err(|e| Refused::Invalid(e.to_string()))?
                .claims;
        let c: Claims = serde_json::from_value(serde_json::Value::Object(claims.clone()))
            .map_err(|e| Refused::Invalid(e.to_string()))?;
        Ok(Token {
            uid: c.sub,
            email: c.email,
            email_verified: c.email_verified,
            provider: c.firebase.sign_in_provider,
            claims,
        })
    }

    /// The token's claims, where it is [verified](Auth::verify) and for a verified address the
    /// product lets in, signed in with a provider it names.
    pub async fn admit(&self, token: &str) -> Result<Token, Refused> {
        if self.config.addresses.is_empty() && self.domains.is_empty() {
            return Err(Refused::Unready("no address is let in".into()));
        }
        let t = self.verify(token).await?;
        if !self.lets_in(&t.email)
            || !t.email_verified
            || !self.config.providers.contains(&t.provider)
        {
            return Err(Refused::NotLetIn);
        }
        Ok(t)
    }

    /// The token's address, where it is one let in ([`Auth::admit`]).
    pub async fn check(&self, token: &str) -> Result<String, Refused> {
        self.admit(token).await.map(|t| t.email)
    }

    /// A new session's name, for the cookie, keeping no address.
    pub fn open(&self) -> String {
        self.open_session(None)
    }

    /// A new session's name, for the cookie, keeping the address it was opened for (trimmed, ASCII-lowercased).
    /// A blank address keeps none.
    pub fn open_for(&self, address: &str) -> String {
        let address = address.trim().to_ascii_lowercase();
        self.open_session((!address.is_empty()).then_some(address))
    }

    fn open_session(&self, address: Option<String>) -> String {
        let id = random();
        let now = (self.clock)();
        let mut s = self.sessions.lock().unwrap();
        s.retain(|_, session| now.saturating_duration_since(session.at) < self.config.session);
        s.insert(id.clone(), Session { at: now, address });
        id
    }

    /// Whether the request's cookie names a session that stands.
    pub fn signed_in(&self, cookie_header: &str) -> bool {
        let Some(id) = cookie(cookie_header, &self.config.cookie) else {
            return false;
        };
        let now = (self.clock)();
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|session| now.saturating_duration_since(session.at) < self.config.session)
    }

    /// The address of the session that the request's cookie names, while it stands.
    pub fn address(&self, cookie_header: &str) -> Option<String> {
        let id = cookie(cookie_header, &self.config.cookie)?;
        let now = (self.clock)();
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .filter(|session| now.saturating_duration_since(session.at) < self.config.session)
            .and_then(|session| session.address.clone())
    }

    pub fn close(&self, cookie_header: &str) {
        if let Some(id) = cookie(cookie_header, &self.config.cookie) {
            self.sessions.lock().unwrap().remove(id);
        }
    }

    /// The Set-Cookie for a session, or for none (`id` empty), which ends it.
    pub fn set_cookie(&self, id: &str) -> String {
        let age = if id.is_empty() {
            0
        } else {
            self.config.session.as_secs()
        };
        let name = &self.config.cookie;
        format!("{name}={id}; Path=/; Max-Age={age}; Secure; HttpOnly; SameSite=Strict")
    }
}

/// The value of the cookie `name` in a Cookie header.
fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == name && !v.is_empty()).then_some(v)
    })
}

/// 256 random bits, in hex: a name no one can guess.
pub fn random() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("the system's randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
