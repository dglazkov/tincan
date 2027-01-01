//! One token cache for every caller with a fetch of its own (crux#650): `TokenProvider`'s Google
//! access tokens, and `store`'s IAM custom tokens, hold, share and refresh a token by this code.
//!
//! - A token is held until it is due: its life less its headroom (`Fresh`).
//! - One fetch serves every caller that asks while it goes, its error included (crux#626).
//! - A fetch dropped part way, as when its caller's future is cancelled, is cleared, so the
//!   callers that waited on it and those after fetch again (crux#626).
//! - While a due token is fetched again, a caller that would wait is served the held token as long
//!   as half its headroom is left (crux#639): a slow or stalled fetch holds up only the caller that
//!   runs it.
//!
//! Time is tokio's clock, so a test can pause and move it.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use crate::Error;

/// How long before a token whose life Google states it is fetched again.
const TOKEN_REFRESH_HEADROOM: Duration = Duration::from_secs(300);

/// A fetched token, the least it lives, and how long before that end it is fetched again. Its
/// `Debug` never says the token.
pub struct Fresh {
    token: String,
    life: Duration,
    headroom: Duration,
}

impl Fresh {
    /// A token whose life its issuer states (`expires_in`, `expiresIn`), or that is minted afresh:
    /// fetched again 5 minutes before it ends.
    pub fn stated(token: impl Into<String>, life: Duration) -> Self {
        Self::new(token, life, TOKEN_REFRESH_HEADROOM)
    }

    /// A token that lives at least `life`, fetched again `headroom` before that end.
    pub fn new(token: impl Into<String>, life: Duration, headroom: Duration) -> Self {
        Self {
            token: token.into(),
            life,
            headroom,
        }
    }

    /// The token and the least it lives.
    pub fn with_life(self) -> (String, Duration) {
        (self.token, self.life)
    }

    /// The token as the cache holds it, fetched at `now`.
    fn held(self, now: Instant) -> Held {
        Held {
            refresh_at: now + self.life.saturating_sub(self.headroom),
            serve_until: now + self.life.saturating_sub(self.headroom / 2),
            token: self.token,
        }
    }
}

impl std::fmt::Debug for Fresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fresh")
            .field("token", &format_args!("<redacted>"))
            .field("life", &self.life)
            .field("headroom", &self.headroom)
            .finish()
    }
}

/// A cached token, when it is due to be fetched again, and until when callers may still be
/// served it while that fetch goes: half its headroom before the least it lives (crux#639).
#[derive(Clone)]
struct Held {
    token: String,
    refresh_at: Instant,
    serve_until: Instant,
}

/// What every caller sharing a fetch is told: the token, or the fetch's error.
type Answer = Option<Result<String, Error>>;

/// The token held and the fetch now going, if any, under one lock.
#[derive(Default)]
struct Slot {
    token: Option<Held>,
    /// The token before that one: a call it began may still be answered (crux#733).
    replaced: Option<String>,
    fetching: Option<watch::Receiver<Answer>>,
}

/// A cloneable cache of one token: clones share it, and `TokenCache::new` makes another, empty.
/// Give each identity a cache of its own, so a token is served only to callers of the identity it
/// was fetched for (crux#629). Its `Debug` never says the token.
#[derive(Clone, Default)]
pub struct TokenCache {
    slot: Arc<Mutex<Slot>>,
}

impl std::fmt::Debug for TokenCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenCache")
    }
}

/// What a caller does once it has looked at the cache: wait on the fetch going, or fetch.
enum Step {
    Wait(watch::Receiver<Answer>),
    Fetch(watch::Sender<Answer>, watch::Receiver<Answer>),
}

impl TokenCache {
    /// An empty cache, shared by nothing else.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the held token while it is not due, or else one fetched token for every caller
    /// that asks while it is fetched: the first caller runs `fetch`, and the rest wait for its
    /// answer, error included. A caller that finds no fetch going, as after one failed or was
    /// dropped part way, fetches again. While a fetch goes, a caller that would wait on it is
    /// served the held token instead, as long as half its headroom is left.
    pub async fn token<F, Fut>(&self, fetch: F) -> Result<String, Error>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Fresh, Error>>,
    {
        let mut fetch = Some(fetch);
        loop {
            // Holds the lock only in this block, never across an await.
            let step = {
                let mut slot = self.lock();
                let now = Instant::now();
                match (&slot.token, &slot.fetching) {
                    (Some(held), _) if now < held.refresh_at => {
                        return Ok(held.token.clone());
                    }
                    (Some(held), Some(_)) if now < held.serve_until => {
                        return Ok(held.token.clone());
                    }
                    (_, Some(going)) => Step::Wait(going.clone()),
                    (_, None) => {
                        let (tx, rx) = watch::channel(None);
                        slot.fetching = Some(rx.clone());
                        Step::Fetch(tx, rx)
                    }
                }
            };
            match step {
                Step::Wait(mut going) => {
                    let done = match going.wait_for(Option::is_some).await {
                        Ok(done) => done.clone(),
                        // The fetching caller was dropped before it answered: look again.
                        Err(_) => None,
                    };
                    if let Some(result) = done {
                        return result;
                    }
                }
                Step::Fetch(tx, mine) => {
                    let fetching = Fetching { cache: self, mine };
                    let fetch = fetch.take().expect("a caller fetches at most once");
                    let result = fetch().await.map(|fresh| fresh.held(Instant::now()));
                    {
                        let mut slot = self.lock();
                        if let Ok(held) = &result {
                            slot.replaced = slot.token.replace(held.clone()).map(|old| old.token);
                        }
                        fetching.release(&mut slot);
                    }
                    let result = result.map(|held| held.token);
                    tx.send_replace(Some(result.clone()));
                    return result;
                }
            }
        }
    }

    /// The token held, due or not, and the one it replaced: what to redact from an error.
    pub fn secrets(&self) -> Vec<String> {
        let slot = self.lock();
        let held = slot.token.iter().map(|held| held.token.clone());
        held.chain(slot.replaced.clone()).collect()
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The fetching caller's hold on `Slot::fetching`: dropped part way, as when its future is
/// cancelled, it clears the slot so waiters and later callers fetch again.
struct Fetching<'a> {
    cache: &'a TokenCache,
    mine: watch::Receiver<Answer>,
}

impl Fetching<'_> {
    /// Clears the slot while it still holds this caller's fetch, under the lock the caller holds.
    fn release(&self, slot: &mut Slot) {
        if slot
            .fetching
            .as_ref()
            .is_some_and(|going| going.same_channel(&self.mine))
        {
            slot.fetching = None;
        }
    }
}

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        self.release(&mut self.cache.lock());
    }
}
